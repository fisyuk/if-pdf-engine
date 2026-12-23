# Build of the Symbol and ZapfDingbats substitution fonts — Type 1 (.pfa). Run — from make.sh:
# python -I build.py <DejaVuSans.ttf> <LICENSE DejaVu> <fonts/> <encodings.rs> <output>
#
# Glyph: name (D.5/D.6, AFM additions) → Unicode (pua.tsv, then the AGL: Symbol — glyphlist.txt,
# ZapfDingbats — zapfdingbats.txt, then glyphlist.txt) → DejaVu Sans 2.37 glyph. Outline × 1000/upem, points
# rounded to integers, the x offset — the rounded half of the difference between the AFM width and its own. The
# hsbw width — WX from the AFM (copies in the output folder). The built-in encoding — the table D.5/D.6 of encodings.rs
# and the AFM codes (C >= 0) that the table lacks: for ZapfDingbats — 128–141, for Symbol — none.
# The output has no dates and no random bytes: eexec and charstring are encrypted with zero seeds.
import math
import re
import sys

from fontTools.misc import eexec
from fontTools.misc.psCharStrings import T1CharString
from fontTools.pens.basePen import BasePen
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

# AFM additions to the ZAPF_DINGBATS table (D.6): codes 128–141 of the Core 14 metrics (decision 2026-12-06).
DINGBATS_EXTRA = {
    128: "a89",
    129: "a90",
    130: "a93",
    131: "a94",
    132: "a91",
    133: "a92",
    134: "a205",
    135: "a85",
    136: "a206",
    137: "a86",
    138: "a87",
    139: "a88",
    140: "a95",
    141: "a96",
}

FONTS = [
    # (the encodings.rs table, AFM, FontName, FullName, the AGL lists in order, expected AFM additions)
    ("SYMBOL", "Symbol.afm", "PDFESymbol-Regular", "PDFE Symbol", ["glyphlist.txt"], {}),
    (
        "ZAPF_DINGBATS",
        "ZapfDingbats.afm",
        "PDFEDingbats-Regular",
        "PDFE Dingbats",
        ["zapfdingbats.txt", "glyphlist.txt"],
        DINGBATS_EXTRA,
    ),
]

# The notice lines — verbatim from the DejaVu LICENSE (checked below).
COPYRIGHT = [
    "Copyright (c) 2003 by Bitstream, Inc. All Rights Reserved.",
    "Copyright (c) 2006 by Tavmjong Bah. All Rights Reserved.",
    "DejaVu changes are in public domain.",
]
NOTICE = [
    "Fonts are (c) Bitstream (see below). DejaVu changes are in public domain.",
    "Glyphs imported from Arev fonts are (c) Tavmjong Bah (see below)",
    "Bitstream Vera is a trademark of Bitstream, Inc.",
]
NOTICE_TAIL = (
    "Derived from DejaVu Sans 2.37; \"below\" is the license text in the comment header"
    " of this file. Advance widths from Adobe Core 14 AFM."
)


def otround(x):
    return int(math.floor(x + 0.5))


def ps_string(s):
    assert all(32 <= ord(c) < 127 for c in s), s
    return "(" + s.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)") + ")"


def table(rs, name):
    body = re.search(r"const %s: \[&str; 256\] = \[(.*?)\];" % name, rs, re.S).group(1)
    t = re.findall(r'"([^"]*)"', body)
    assert len(t) == 256, (name, len(t))
    return t


def agl(path):
    m = {}
    for line in open(path, encoding="utf-8"):
        if line.startswith("#") or ";" not in line:
            continue
        n, u = line.strip().split(";")
        if " " not in u:  # only lines with one code, as in the engine
            m[n] = int(u, 16)
    return m


def afm(path):
    """WX widths by name, codes C >= 0 (code → name) and the header lines."""
    wx, codes, hdr = {}, {}, {}
    for line in open(path, encoding="latin-1"):
        if line.startswith("C "):
            f = dict(p.strip().split(" ", 1) for p in line.split(";") if p.strip())
            wx[f["N"]] = int(f["WX"])
            c = int(f["C"])
            if c >= 0:
                assert c < 256 and c not in codes, (path, c)
                codes[c] = f["N"]
        else:
            p = line.split(None, 1)
            if len(p) == 2:
                hdr[p[0]] = p[1].strip()
    return wx, codes, hdr


def builtin(names, codes, extra):
    """Built-in encoding: the table D.5/D.6 and the AFM codes outside it.

    The build fails if, on a shared code, the AFM name differs from the table name or the AFM additions
    differ from the expected ones (`extra`: empty for Symbol, codes 128–141 for ZapfDingbats)."""
    enc = list(names)
    added = {}
    for c, n in sorted(codes.items()):
        if names[c]:
            assert names[c] == n, ("AFM name differs from the table", c, n, names[c])
        else:
            added[c] = n
            enc[c] = n
    assert added == extra, ("AFM additions are not the expected ones", added)
    return enc


class Collect(BasePen):
    """Outlines in absolute points; BasePen converts quadratic segments to cubic ones."""

    def __init__(self):
        super().__init__(None)
        self.contours = []

    def _moveTo(self, pt):
        self.contours.append([("M", pt)])

    def _lineTo(self, pt):
        self.contours[-1].append(("L", pt))

    def _curveToOne(self, a, b, c):
        self.contours[-1].append(("C", a, b, c))

    def _closePath(self):
        pass

    def _endPath(self):
        pass


def charstring(contours, wx, shift):
    prog = [0, wx, "hsbw"]
    cur = (0, 0)
    pts = []

    def rel(pt):
        nonlocal cur
        p = (otround(pt[0]) + shift, otround(pt[1]))
        pts.append(p)
        d = [p[0] - cur[0], p[1] - cur[1]]
        cur = p
        return d

    for c in contours:
        prog += rel(c[0][1]) + ["rmoveto"]
        start = cur
        for seg in c[1:]:
            if seg[0] == "L":
                d = rel(seg[1])
                if d != [0, 0]:
                    prog += d + ["rlineto"]
            else:
                prog += rel(seg[1]) + rel(seg[2]) + rel(seg[3]) + ["rrcurveto"]
        if cur != start:  # explicit segment to the start: closepath does not move the current point
            prog += [start[0] - cur[0], start[1] - cur[1], "rlineto"]
            cur = start
        prog += ["closepath"]
    prog += ["endchar"]
    cs = T1CharString(program=prog)
    cs.compile()
    return cs.bytecode, pts


def main():
    ttf, lic_path, fonts, enc_rs, out = sys.argv[1:6]
    lic = open(lic_path, "rb").read()
    flat = " ".join(lic.decode("utf-8").split())
    for s in COPYRIGHT + NOTICE:
        assert s in flat, s
    rs = open(enc_rs, encoding="utf-8").read()
    pua = {}
    for line in open(fonts + "/symbol/pua.tsv", encoding="utf-8"):
        if line.startswith("#") or not line.strip():
            continue
        n, u = line.rstrip("\n").split("\t")
        pua[n] = int(u, 16)
    f = TTFont(ttf)
    cmap = f.getBestCmap()
    gset = f.getGlyphSet()
    k = 1000 / f["head"].unitsPerEm
    for tname, afm_name, fname, full, lists, extra in FONTS:
        wx, codes, hdr = afm(out + "/" + afm_name)
        names = builtin(table(rs, tname), codes, extra)
        maps = [agl(fonts + "/../../ifpdf-content/fonts/agl/" + p) for p in lists]
        cs, empty, bbox = {}, [], [None] * 4
        for n in sorted(set(x for x in names if x)):
            u = pua.get(n)
            if u is None:
                u = next(m[n] for m in maps if n in m)
            w = wx[n]
            if u not in cmap:
                assert n in pua, n
                empty.append(n)
                cs[n] = charstring([], w, 0)[0]
                continue
            g = cmap[u]
            rec = DecomposingRecordingPen(gset)
            gset[g].draw(rec)
            col = Collect()
            rec.replay(TransformPen(col, (k, 0, 0, k, 0, 0)))
            shift = otround((w - gset[g].width * k) / 2)
            cs[n], pts = charstring(col.contours, w, shift)
            for x, y in pts:
                bbox = [
                    x if bbox[0] is None else min(bbox[0], x),
                    y if bbox[1] is None else min(bbox[1], y),
                    x if bbox[2] is None else max(bbox[2], x),
                    y if bbox[3] is None else max(bbox[3], y),
                ]
        cs[".notdef"] = charstring([], 0, 0)[0]
        head = [
            "%!PS-AdobeFont-1.0: " + fname + " 2.37",
            "%%Title: " + fname,
            "% " + full + ": glyphs from DejaVu Sans 2.37 (license below), advance widths from",
            "% Adobe Core 14 AFM " + afm_name + " (widths carried into this Type 1 font; the AFM",
            "% files and MustRead.html are distributed unmodified with the font sources).",
            "% Built by crates/pdfe-font/fonts/symbol/build.py (if-pdf-engine).",
            "% ---- DejaVu fonts LICENSE (typographic quotes shown as ASCII quotes) ----",
        ]
        # The file is ASCII only: strict Type 1 parsers accept no other bytes, comments included.
        text = lic.decode("utf-8").replace("\u201c", '"').replace("\u201d", '"')
        assert text.isascii()
        head += [("% " + x).rstrip() for x in text.split("\n")]
        if head[-1] == "%":
            head.pop()
        head += [
            "% ---- end of LICENSE ----",
            "12 dict begin",
            "/FontInfo 9 dict dup begin",
            "/version (2.37) readonly def",
            "/Notice " + ps_string(" ".join(NOTICE) + " " + NOTICE_TAIL) + " readonly def",
            "/Copyright " + ps_string(" ".join(COPYRIGHT)) + " readonly def",
            "/FullName " + ps_string(full) + " readonly def",
            "/FamilyName " + ps_string(full) + " readonly def",
            "/Weight (Regular) readonly def",
            "/ItalicAngle 0 def",
            "/isFixedPitch false def",
            "/UnderlinePosition " + hdr["UnderlinePosition"] + " def",
            "/UnderlineThickness " + hdr["UnderlineThickness"] + " def",
            "end readonly def",
            "/FontName /" + fname + " def",
            "/Encoding 256 array",
            "0 1 255 {1 index exch /.notdef put} for",
        ]
        head += ["dup %d /%s put" % (c, n) for c, n in enumerate(names) if n]
        head += [
            "readonly def",
            "/PaintType 0 def",
            "/FontType 1 def",
            "/FontMatrix [0.001 0 0 0.001 0 0] readonly def",
            "/FontBBox {%d %d %d %d} readonly def" % tuple(bbox),
            "currentdict end",
            "currentfile eexec",
        ]
        priv = [
            b"dup /Private 8 dict dup begin",
            b"/RD {string currentfile exch readstring pop} executeonly def",
            b"/ND {noaccess def} executeonly def",
            b"/NP {noaccess put} executeonly def",
            b"/lenIV 4 def",
            b"/password 5839 def",
            b"/MinFeature {16 16} def",
            b"/BlueValues [] def",
            b"/Subrs 1 array",
        ]
        body = b"\n".join(priv) + b"\n"
        # One 'return' subroutine: strict parsers expect Subrs too, the outlines do not call them.
        ret = T1CharString(program=["return"])
        ret.compile()
        enc = eexec.encrypt(b"\0\0\0\0" + ret.bytecode, 4330)[0]
        body += b"dup 0 %d RD " % len(enc) + enc + b" NP\nND\n"
        body += b"2 index /CharStrings %d dict dup begin\n" % len(cs)
        for n in [".notdef"] + sorted(x for x in cs if x != ".notdef"):
            enc = eexec.encrypt(b"\0\0\0\0" + cs[n], 4330)[0]
            body += b"/%s %d RD " % (n.encode(), len(enc)) + enc + b" ND\n"
        body += b"end\nend\nreadonly put\nnoaccess put\n"
        body += b"dup /FontName get exch definefont pop\nmark currentfile closefile\n"
        hexed = eexec.encrypt(b"\0\0\0\0" + body, 55665)[0].hex()
        data = ("\n".join(head) + "\n").encode("utf-8")
        data += b"".join(hexed[i : i + 64].encode() + b"\n" for i in range(0, len(hexed), 64))
        data += (b"0" * 64 + b"\n") * 8 + b"cleartomark\n"
        open(out + "/" + fname + ".pfa", "wb").write(data)
        print(fname, "glyphs", len(cs), "bytes", len(data), "empty R4:", " ".join(empty) or "-")


main()
