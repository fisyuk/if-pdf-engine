"""Subsetting of Noto Sans CJK and measuring the delivery size.

A preparation tool, not a dependency of the product: fontTools (MIT) from a separate venv,
compression — zlib (stdlib) and the external zstd, brotli, xz.

Run: <venv>/bin/python -I subset.py SRC.otf SETS_DIR OUT_DIR VARIANT...
VARIANT — 'set_name[:features][:hint]': the set is the file SETS_DIR/<name>.txt;
features — 'vert' (keep GSUB vert/vrt2) or 'none'; hint — 'hint' or 'nohint';
then flags: 'desub' — CFF without subroutines, 'notdef' — .notdef with an outline (by default
empty, the sizes were measured with an outline).
Output name — OUT_DIR/<source>.<set>.<features>.<hint>[.desub][.notdef].otf.
Prints TSV: variant, glyphs, code points, OTF bytes, zlib-9, zstd-19, brotli-11, xz-9e.
"""
import pathlib
import subprocess
import sys
import zlib

from fontTools import subset
from fontTools.ttLib import TTFont

DROP = ["DSIG", "BASE", "GPOS", "GDEF", "VORG", "vhea", "vmtx"]


def packed(path):
    raw = path.read_bytes()
    sizes = [len(raw), len(zlib.compress(raw, 9))]
    for cmd in (["zstd", "-19", "--long=27", "-c", "-q"], ["brotli", "-q", "11", "-c"], ["xz", "-9e", "-c"]):
        sizes.append(len(subprocess.run(cmd + [str(path)], check=True, capture_output=True).stdout))
    return sizes


def main():
    src, sets, out = (pathlib.Path(a) for a in sys.argv[1:4])
    out.mkdir(parents=True, exist_ok=True)
    print("variant\tglyphs\tcodepoints\totf\tzlib9\tzstd19\tbrotli11\txz9e")
    for variant in sys.argv[4:]:
        parts = variant.split(":")
        name = parts[0]
        features = parts[1] if len(parts) > 1 else "none"
        hint = parts[2] if len(parts) > 2 else "hint"
        desub = "desub" in parts[3:]
        notdef = "notdef" in parts[3:]
        cps = [int(l[2:], 16) for l in (sets / f"{name}.txt").read_text().split()]
        opts = subset.Options()
        opts.layout_features = ["vert", "vrt2"] if features == "vert" else []
        opts.drop_tables += DROP if features == "vert" else DROP + ["GSUB"]
        opts.hinting = hint == "hint"
        opts.desubroutinize = desub
        opts.notdef_outline = notdef
        opts.name_IDs = ["*"]
        opts.name_languages = ["*"]
        opts.recalc_bounds = True
        font = TTFont(src, lazy=False, recalcTimestamp=False)
        sub = subset.Subsetter(options=opts)
        sub.populate(unicodes=cps)
        sub.subset(font)
        flags = ('.desub' if desub else '') + ('.notdef' if notdef else '')
        dst = out / f"{src.stem}.{name}.{features}.{hint}{flags}.otf"
        font.save(dst)
        glyphs = TTFont(dst, lazy=True)["maxp"].numGlyphs
        print("\t".join(map(str, [variant, glyphs, len(cps)] + packed(dst))), flush=True)


main()
