"""Character sets for subsetting Noto Sans CJK.

Writes files of Unicode code points (one per line, `U+XXXX`) into the folder OUT:
  jis0208.txt  — JIS X 0208 (all two-byte EUC-JP codes without the 0x8F prefix)
  jis0201.txt  — JIS X 0201: ASCII 0x20–0x7E and half-width katakana (EUC-JP 0x8E xx)
  gb2312.txt   — GB 2312 (all two-byte EUC-CN codes)
  ksx1001.txt  — KS X 1001 (all two-byte EUC-KR codes)
  big5.txt     — the whole of Big5 (the Python `big5` codec)
  big5l1.txt   — Big5, hanzi level 1 (0xA440–0xC67E) and symbols 0xA140–0xA3BF
Source of the tables — the codecs of the Python standard library (PSF licence), only as
a preparation tool. Run: python3 -I charsets.py OUT
"""
import pathlib
import sys


def two_byte(codec, lead, trail, prefix=b""):
    out = set()
    for a in lead:
        for b in trail:
            try:
                s = (prefix + bytes([a, b])).decode(codec)
            except UnicodeDecodeError:
                continue
            if len(s) == 1:
                out.add(ord(s))
    return out


def write(path, cps):
    path.write_text("".join(f"U+{c:04X}\n" for c in sorted(cps)))


def main():
    out = pathlib.Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    hi = range(0xA1, 0xFF)
    sets = {
        "jis0208": two_byte("euc_jp", hi, hi),
        "jis0201": set(range(0x20, 0x7F)) | two_byte("euc_jp", [0x8E], range(0xA1, 0xE0)),
        "gb2312": two_byte("gb2312", hi, hi),
        "ksx1001": two_byte("euc_kr", hi, hi),
    }
    trail = list(range(0x40, 0x7F)) + list(range(0xA1, 0xFF))
    big5 = {}
    for a in range(0xA1, 0xFA):
        for b in trail:
            try:
                s = bytes([a, b]).decode("big5")
            except UnicodeDecodeError:
                continue
            if len(s) == 1:
                big5[(a << 8) | b] = ord(s)
    sets["big5"] = set(big5.values())
    sets["big5l1"] = {u for c, u in big5.items() if 0xA140 <= c <= 0xC67E}
    for name, cps in sets.items():
        write(out / f"{name}.txt", cps)
        print(name, len(cps))
    union = sets["jis0208"] | sets["jis0201"] | sets["gb2312"] | sets["ksx1001"]
    write(out / "union3.txt", union)
    print("union3", len(union))
    for extra in ("big5l1", "big5"):
        u = union | sets[extra]
        write(out / f"union3_{extra}.txt", u)
        print(f"union3+{extra}", len(u), "big5 not in union3:", len(sets[extra] - union))


main()
