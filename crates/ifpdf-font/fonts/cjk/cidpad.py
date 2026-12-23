"""Substitution TTF for CIDs with empty glyphs 1…N:
in gs the fallback path 'GID = CID' then draws nothing, the real glyphs come after N.
A preparation tool, not a dependency of the product: fontTools (MIT) from a separate venv.

Run: <venv>/bin/python -I cidpad.py IN.ttf OUT.ttf N
N — the largest CID of the four ROS (30,571 for Adobe-GB1-6). An empty glyph has no outline,
width 0 (the width of a CID font is set by /W and /DW). The head dates are not recalculated.
"""
import sys

from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._g_l_y_f import Glyph


def main():
    src, dst, n = sys.argv[1], sys.argv[2], int(sys.argv[3])
    font = TTFont(src, lazy=False, recalcTimestamp=False)
    order = font.getGlyphOrder()
    if n + len(order) > 65535:
        sys.exit(f"glyphs {n + len(order)} > 65535")
    for tag in list(font.keys()):
        font[tag]
    pads = [f"cid{i:05d}" for i in range(1, n + 1)]
    assert not set(pads) & set(order), "the names of the empty glyphs coincide with the names in the font (post 2.0?)"
    new = order[:1] + pads + order[1:]
    glyf, hmtx = font["glyf"], font["hmtx"]
    for p in pads:
        glyf.glyphs[p] = Glyph()
        hmtx.metrics[p] = (0, 0)
    glyf.glyphOrder = new
    font.setGlyphOrder(new)
    font["maxp"].numGlyphs = len(new)
    font.save(dst)
    print(f"{src}\t{len(order)}\t->\t{dst}\t{len(new)}")


main()
