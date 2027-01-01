"""Build a private-use font for the macOS tab label experiment."""
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path

# Original quadratic outlines in a 300 by 420 unit box. Rotate 6 to draw 9.
DIGITS = [
    (  # 0
        "M150 420 Q296 420 296 210 Q296 0 150 0 Q4 0 4 210 Q4 420 150 420 Z M150 356 Q78 356 "
        "78 210 Q78 64 150 64 Q222 64 222 210 Q222 356 150 356 Z"
    ),
    (  # 1
        "M30 320 L144 412 H206 V8 H132 V326 L60 268 Z"
    ),
    (  # 2
        "M12 8 V62 L172 225 Q213 268 213 300 Q213 357 151 357 Q89 357 81 288 H9 Q14 420 153 "
        "420 Q286 420 286 304 Q286 243 221 181 L111 74 H292 V8 Z"
    ),
    (  # 3
        "M15 301 Q26 420 151 420 Q281 420 281 313 Q281 245 219 218 Q291 200 291 119 Q291 0 "
        "149 0 Q12 0 6 121 H78 Q84 62 149 62 Q217 62 217 123 Q217 186 143 186 H107 V244 H142 "
        "Q210 244 210 304 Q210 358 150 358 Q92 358 85 301 Z"
    ),
    (  # 4
        "M3 96 V153 L169 412 H252 V159 H298 V96 H252 V8 H181 V96 Z M78 159 H181 V322 Z"
    ),
    (  # 5
        "M26 412 H272 V348 H88 L81 243 Q109 269 163 269 Q292 269 292 139 Q292 0 149 0 Q20 0 "
        "9 114 H81 Q92 62 149 62 Q219 62 219 138 Q219 210 148 210 Q101 210 80 175 H14 Z"
    ),
    (  # 6
        "M281 313 H210 Q198 358 153 358 Q79 358 77 229 Q107 271 171 271 Q292 271 292 139 "
        "Q292 0 152 0 Q6 0 6 196 Q6 420 155 420 Q263 420 281 313 Z M150 210 Q81 210 81 136 "
        "Q81 61 150 61 Q220 61 220 136 Q220 210 150 210 Z"
    ),
    (  # 7
        "M9 412 H291 V353 L139 8 H58 L211 344 H9 Z"
    ),
    (  # 8
        "M150 420 Q281 420 281 313 Q281 248 220 218 Q295 193 295 119 Q295 0 150 0 Q5 0 5 119 "
        "Q5 193 80 218 Q19 248 19 313 Q19 420 150 420 Z M150 362 Q89 362 89 305 Q89 246 150 "
        "246 Q211 246 211 305 Q211 362 150 362 Z M150 187 Q79 187 79 123 Q79 60 150 60 Q221 "
        "60 221 123 Q221 187 150 187 Z"
    ),
]
BASE = 0x10F000
WIDTH = 446
glyphs = {".notdef": TTGlyphPen(None).glyph()}
metrics = {".notdef": (WIDTH, 0)}
cmap = {}


def draw(pen, digit, y):
    if digit == 10:
        return
    x = (WIDTH - 300) // 2
    if digit == 9:
        transform = (-1, 0, 0, -1, x + 300, y + 420)
        digit = 6
    else:
        transform = (1, 0, 0, 1, x, y)
    parse_path(DIGITS[digit], TransformPen(pen, transform))


# 10 means blank in either position. Skip the final all-blank pair.
for i in range(120):
    name = f"pair{i}"
    pen = TTGlyphPen(None)
    draw(pen, i // 11, 380)
    draw(pen, i % 11, -170)
    # A zero-area line anchors the empty row without painting a pixel.
    if i % 11 == 10 or i // 11 == 10:
        edge = -170 if i % 11 == 10 else 800
        pen.moveTo((220, edge))
        pen.lineTo((221, edge))
        pen.closePath()
    glyphs[name] = pen.glyph()
    metrics[name] = (WIDTH, min(x for x, _ in glyphs[name].coordinates))
    cmap[BASE + i] = name

# Insert a zero-width separator after the middle column (odd length)
# or between the middle columns (even length).
for i in range(4):
    x = -WIDTH // 2 if i % 2 == 0 else 0
    y = 40 if i < 2 else 590
    pen = TTGlyphPen(None)
    pen.moveTo((x, y + 75))
    pen.qCurveTo((x + 75, y + 75), (x + 75, y))
    pen.qCurveTo((x + 75, y - 75), (x, y - 75))
    pen.qCurveTo((x - 75, y - 75), (x - 75, y))
    pen.qCurveTo((x - 75, y + 75), (x, y + 75))
    pen.closePath()
    name = f"separator{i}"
    glyphs[name] = pen.glyph()
    metrics[name] = (0, x - 75)
    cmap[BASE + 0x100 + i] = name

fb = FontBuilder(1000, isTTF=True)
fb.setupGlyphOrder(list(glyphs))
fb.setupCharacterMap(cmap)
fb.setupGlyf(glyphs)
fb.setupHorizontalMetrics(metrics)
fb.setupHorizontalHeader(ascent=850, descent=-200)
fb.setupNameTable(dict(familyName="Rex Stack", styleName="Regular", version="Version 1.500",
                       psName="RexStack-Regular", fullName="Rex Stack Regular"))
fb.setupOS2(sTypoAscender=850, sTypoDescender=-200, usWinAscent=850, usWinDescent=200)
fb.font["head"].fontRevision = 1.5
fb.setupPost()
fb.save("RexStack.ttf")
