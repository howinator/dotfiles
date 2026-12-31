"""Build a private-use font for the macOS tab label experiment."""
from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

# Each octal digit describes one row of a three-pixel-wide numeral.
DIGITS = [
    "75557", "26227", "71747", "71717", "55711",
    "74717", "74757", "71122", "75757", "75717", "00000", "71202",
]
BASE = 0x10F000
WIDTH = 446
glyphs = {".notdef": TTGlyphPen(None).glyph()}
metrics = {".notdef": (WIDTH, 0)}
cmap = {}
layers = {}


def draw(pen, digit, y, left=55):
    for row, bits in enumerate(DIGITS[digit]):
        for column in range(3):
            if int(bits) & (4 >> column):
                x = left + column * 112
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
    # Keep single rows aligned when a client centers runs by their ink bounds.
    if i % 11 == 10 or i // 11 == 10:
        edge = -145 if i % 11 == 10 else 775
        pen.moveTo((220, edge))
        pen.lineTo((221, edge))
        pen.lineTo((220, edge + (1 if edge < 0 else -1)))
        pen.closePath()
    glyphs[name] = pen.glyph()
    metrics[name] = (WIDTH, 55)
    cmap[BASE + i] = name

# A zero-advance circle follows the upper row. Center it under 1-10 digits.
colors = [(0.34, 0.84, 0.52, 1), (1, 0.77, 0.26, 1),
          (0.90, 0.91, 0.95, 1), (1, 0.35, 0.36, 1),
          (0.75, 0.46, 1, 1), (1, 0.35, 0.36, 1), (1, 1, 1, 1)]
for count in range(1, 11):
    x = -WIDTH * count // 2
    pen = TTGlyphPen(None)
    # Eight quadratic segments keep the small dot round.
    pen.moveTo((x, 205))
    pen.qCurveTo((x + 68, 205), (x + 165, 108), (x + 165, 40))
    pen.qCurveTo((x + 165, -28), (x + 68, -125), (x, -125))
    pen.qCurveTo((x - 68, -125), (x - 165, -28), (x - 165, 40))
    pen.qCurveTo((x - 165, 108), (x - 68, 205), (x, 205))
    pen.closePath()
    dot = f"dot{count}"
    glyphs[dot] = pen.glyph()
    metrics[dot] = (0, x - 165)
    question = TTGlyphPen(None)
    draw(question, 11, -145, x - 168)
    glyphs[f"ask{count}"] = question.glyph()
    metrics[f"ask{count}"] = (0, x - 168)

    # Eyes use a dark pupil layer on top of white ovals.
    for part, dx, rx, ry in [("eyes", 0, 112, 170), ("pupils", 40, 55, 98)]:
        eye = TTGlyphPen(None)
        for center in (x - 133 + dx, x + 133 + dx):
            eye.moveTo((center, 40 + ry))
            eye.qCurveTo((center + rx, 40 + ry), (center + rx, 40))
            eye.qCurveTo((center + rx, 40 - ry), (center, 40 - ry))
            eye.qCurveTo((center - rx, 40 - ry), (center - rx, 40))
            eye.qCurveTo((center - rx, 40 + ry), (center, 40 + ry))
            eye.closePath()
        glyphs[f"{part}{count}"] = eye.glyph()
        metrics[f"{part}{count}"] = (0, x - 133 + dx - rx)

    for color in range(len(colors)):
        name = f"{dot}.{color}"
        shape = {5: f"ask{count}", 6: f"eyes{count}"}.get(color, dot)
        glyphs[name] = glyphs[shape]
        metrics[name] = metrics[shape]
        layers[name] = [(shape, color)]
        if color == 6:
            layers[name].append((f"pupils{count}", 7))
        cmap[BASE + 120 + (count - 1) * len(colors) + color] = name

fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(list(glyphs))
fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics(metrics)
fb.setupHorizontalHeader(ascent=850, descent=-200)
fb.setupNameTable(dict(familyName="Rex Stack", styleName="Regular",
                       psName="RexStack-Regular", fullName="Rex Stack Regular"))
fb.setupOS2(sTypoAscender=850, sTypoDescender=-200, usWinAscent=850, usWinDescent=200)
fb.font["head"].fontRevision = 1.2
fb.setupPost()
fb.font["CPAL"] = buildCPAL([colors + [(0.07, 0.07, 0.1, 1)]])
fb.font["COLR"] = buildCOLR(layers, version=0)
fb.save("RexStack.ttf")
