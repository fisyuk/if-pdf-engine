"""Character set of the CJK font: union3 ∪ Big5 level 1 ∪ all the Unicode values
of Adobe-*-UCS2 for the CIDs of the base supplements (Japan1-2, GB1-2, CNS1-0, Korea1-1), except hanzi
and hangul; separately — the same set with the whole UHC hangul (11,172 syllables).

The largest CID of a supplement — from the file cmap-resources `Adobe-<ROS>-<N>/CMap/Adobe-<ROS>-<N>`
(the last cidrange). For a mapping to several scalars the first is taken; CID 0 (U+FFFD) is
not taken. Standard library only, the font's cmap is read by hand (format 4 and 12).

Run: python3 -I ucs2_extra.py PDF2UNICODE_DIR CMAP_RESOURCES_ROOT SETS_DIR FONT OUT_DIR
SETS_DIR — the output of charsets.py (union3.txt, union3_big5l1.txt are needed); FONT — the source OTF
(coverage); OUT_DIR — writes ucs2base.txt, set5.txt, set5_uhc.txt (one `U+XXXX` per line).
"""
import pathlib
import re
import struct
import sys

BASE = {"Japan1": ("Adobe-Japan1-7", 2), "GB1": ("Adobe-GB1-6", 2),
        "CNS1": ("Adobe-CNS1-7", 0), "Korea1": ("Adobe-Korea1-2", 1)}
HAN = [(0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xF900, 0xFAFF), (0x20000, 0x3134F)]
HANGUL = [(0x1100, 0x11FF), (0x3130, 0x318F), (0xA960, 0xA97F), (0xAC00, 0xD7AF), (0xD7B0, 0xD7FF)]
UHC = set(range(0xAC00, 0xD7A4))


def inside(u, ranges):
    return any(a <= u <= b for a, b in ranges)


def max_cid(path):
    text = path.read_text(encoding="latin-1")
    best = 0
    for sec in re.finditer(r"begincidrange(.*?)endcidrange", text, re.S):
        for lo, hi, cid in re.findall(r"<([0-9a-fA-F]+)>\s*<([0-9a-fA-F]+)>\s*(\d+)", sec.group(1)):
            best = max(best, int(cid) + int(hi, 16) - int(lo, 16))
    return best


def first_scalar(hexstr):
    s = bytes.fromhex(hexstr).decode("utf-16-be", errors="replace")
    return ord(s[0]) if s else None


def ucs2(path):
    text = path.read_text(encoding="latin-1")
    out = {}
    for sec in re.finditer(r"beginbfchar(.*?)endbfchar", text, re.S):
        for a, b in re.findall(r"<([0-9a-fA-F]+)>\s*<([0-9a-fA-F]+)>", sec.group(1)):
            out[int(a, 16)] = first_scalar(b)
    for sec in re.finditer(r"beginbfrange(.*?)endbfrange", text, re.S):
        for a, b, c in re.findall(r"<([0-9a-fA-F]+)>\s*<([0-9a-fA-F]+)>\s*<([0-9a-fA-F]+)>", sec.group(1)):
            lo, hi, base = int(a, 16), int(b, 16), int(c, 16)
            for k in range(hi - lo + 1):
                out[lo + k] = first_scalar((base + k).to_bytes(len(c) // 2, "big").hex())
    return out


def font_unicodes(path):
    d = path.read_bytes()
    n = struct.unpack(">H", d[4:6])[0]
    tabs = {d[12 + 16 * i:16 + 16 * i]: struct.unpack(">II", d[20 + 16 * i:28 + 16 * i]) for i in range(n)}
    off, _ = tabs[b"cmap"]
    cnt = struct.unpack(">H", d[off + 2:off + 4])[0]
    out = set()
    for i in range(cnt):
        _, _, so = struct.unpack(">HHI", d[off + 4 + 8 * i:off + 12 + 8 * i])
        s = off + so
        fmt = struct.unpack(">H", d[s:s + 2])[0]
        if fmt == 12:
            ng = struct.unpack(">I", d[s + 12:s + 16])[0]
            for k in range(ng):
                a, b, _ = struct.unpack(">III", d[s + 16 + 12 * k:s + 28 + 12 * k])
                out.update(range(a, b + 1))
        elif fmt == 4:
            segx2 = struct.unpack(">H", d[s + 6:s + 8])[0]
            k = segx2 // 2
            ends = struct.unpack(f">{k}H", d[s + 14:s + 14 + segx2])
            starts = struct.unpack(f">{k}H", d[s + 16 + segx2:s + 16 + 2 * segx2])
            for a, b in zip(starts, ends):
                out.update(c for c in range(a, b + 1) if c != 0xFFFF)
    return out


def read_set(path):
    return {int(t[2:], 16) for t in path.read_text().split()}


def write(path, cps):
    path.write_text("".join(f"U+{c:04X}\n" for c in sorted(cps)))


def main():
    p2u, cmaps, sets, font, out = (pathlib.Path(a) for a in sys.argv[1:6])
    out.mkdir(parents=True, exist_ok=True)
    union3 = read_set(sets / "union3.txt")
    base = read_set(sets / "union3_big5l1.txt")
    have = font_unicodes(font)
    allx = set()
    print("ros\tsuppl\tmax_cid\tcids_with_unicode\tnot_han_hangul\tnot_in_union3\tnot_in_union3_big5l1\tnot_in_font")
    for ros, (folder, sup) in BASE.items():
        top = max_cid(cmaps / folder / "CMap" / f"Adobe-{ros}-{sup}")
        table = ucs2(p2u / f"Adobe-{ros}-UCS2")
        us = {u for cid, u in table.items() if 0 < cid <= top and u is not None}
        keep = {u for u in us if not inside(u, HAN) and not inside(u, HANGUL)}
        allx |= keep
        print(f"{ros}\t{sup}\t{top}\t{len(us)}\t{len(keep)}\t{len(keep - union3)}\t{len(keep - base)}\t{len(keep - have)}")
    set5 = base | allx
    write(out / "ucs2base.txt", allx)
    write(out / "set5.txt", set5)
    write(out / "set5_uhc.txt", set5 | UHC)
    print(f"ucs2base\t{len(allx)}\textra_over_union3_big5l1\t{len(allx - base)}\tset5\t{len(set5)}"
          f"\tset5_in_font\t{len(set5 & have)}\tset5_uhc\t{len(set5 | UHC)}\tset5_uhc_in_font\t{len((set5 | UHC) & have)}")


main()
