"""The text of each CID of the five CJK collections (ISO 32000-2, 9.10.2).

python3 -B -I make.py <mapping-resources-pdf folder> <out folder> writes `cid2text.txt` (GB1, CNS1,
Japan1, Korea1, KR one after another; per CID from 0 its text in UTF-8 and a line feed) and
`index.txt` (`<ordering> <offset> <length> <CIDs> <SHA-256 of the section>`).
python3 -B -I make.py --compare <mapping-resources-pdf folder> <folder of cids_*.out> compares with
the format 0 outputs of `s1365_cids` and with the two-byte codes of four legacy encodings.

Sources, both BSD-3-Clause: `pdf2unicode/Adobe-*-UCS2` of mapping-resources-pdf and the CMaps of
`crates/ifpdf-content/cmaps/` (cmap-resources). No measured gs data goes into the table.
"""
import collections
import hashlib
import pathlib
import re
import subprocess
import sys
import unicodedata

REPO = pathlib.Path(__file__).resolve().parents[4]
CMAPS = REPO / "crates/ifpdf-content/cmaps"
UNI = {"GB1": ["UniGB-UCS2-H", "UniGB-UCS2-V"], "CNS1": ["UniCNS-UCS2-H", "UniCNS-UCS2-V"],
       "Japan1": ["UniJIS-UCS2-H", "UniJIS-UCS2-V", "UniJIS-UCS2-HW-H", "UniJIS-UCS2-HW-V"],
       "Korea1": ["UniKS-UCS2-H", "UniKS-UCS2-V"], "KR": []}
INDEX = {n: (int(a), int(b)) for n, a, b, _ in map(str.split, (CMAPS / "index.txt").read_text().splitlines())}
BLOB = b""


def cmap(name):
    """(code length, code) -> CID of a predefined CMap; a later entry wins."""
    global BLOB
    BLOB = BLOB or subprocess.run(["brotli", "-dc", CMAPS / "cmaps.br"], check=True, capture_output=True).stdout
    at, size = INDEX[name]
    text = BLOB[at:at + size].decode("latin1")
    base = re.search(r"/(\S+)\s+usecmap", text)
    out = dict(cmap(base[1])) if base else {}
    for kind, block in re.findall(r"begincid(range|char)(.*?)endcid", text, re.S):
        for line in block.strip().splitlines():
            *codes, cid = line.split()
            lo, hi = codes[0][1:-1], codes[-1][1:-1]
            for k in range(int(hi, 16) - int(lo, 16) + 1):
                out[len(lo) // 2, int(lo, 16) + k] = int(cid) + k
    return out


def ucs2(folder, ordering):
    """CID -> the value of Adobe-<ordering>-UCS2; a range grows as one number: 116 ranges carry into
    the next byte, which 9.10.3 forbids and which the ToUnicode reader of the engine does not do."""
    text = (folder / f"pdf2unicode/Adobe-{ordering}-UCS2").read_text("latin1")
    out = {}
    for kind, block in re.findall(r"beginbf(range|char)(.*?)endbf", text, re.S):
        for line in block.strip().splitlines():
            *codes, dest = [bytes.fromhex(h) for h in re.findall(r"<([0-9A-Fa-f ]+)>", line)]
            lo, hi, first = (int.from_bytes(b) for b in (codes[0], codes[-1], dest))
            for k in range(hi - lo + 1):
                out[lo + k] = (first + k).to_bytes(len(dest)).decode("utf-16-be")
    return out


def selector(c):
    return 0xFE00 <= ord(c) <= 0xFE0F or 0xE0100 <= ord(c) <= 0xE01EF


def unusual(c):
    """A radical, a compatibility ideograph, a private character or a half-width symbol (U+FFE8-FFEE)."""
    u = ord(c)
    return (0x2E80 <= u <= 0x2FDF or 0xF900 <= u <= 0xFAFF or 0x2F800 <= u <= 0x2FA1F or 0xE000 <= u <= 0xF8FF
            or 0xFFE8 <= u <= 0xFFEE or u >= 0xF0000)


def table(folder, ordering):
    """The text of each CID from 0, an empty string where the data give none."""
    std, codes, ascii_ = ucs2(folder, ordering), {}, {}
    for name in UNI[ordering]:
        for (size, u), cid in sorted(cmap(name).items()):
            if size == 2 and chr(u) not in codes.setdefault(cid, []):
                codes[cid].append(chr(u))
    if UNI[ordering]:
        for (_, u), cid in sorted(cmap(UNI[ordering][0]).items(), reverse=True):
            if 0x20 <= u < 0x7F:
                ascii_[cid] = chr(u)
    out = [""]
    for cid in range(1, max(max(std), max(codes, default=0)) + 1):
        raw, own = std.get(cid, ""), codes.get(cid, [])
        variant = any(map(selector, raw))
        value = "".join(c for c in raw if not selector(c)).replace("\u2002", " ")
        if any(c == "\ufffd" or unicodedata.category(c) == "Cc" for c in value):
            value = ""
        usual = next((c for c in own if not unusual(c)), "")
        if cid in ascii_:
            out.append(ascii_[cid])
        elif usual and (ordering == "Korea1" or variant):
            out.append(usual)
        elif value and not any(map(unusual, value)):
            out.append(value)
        else:
            out.append(usual or value or next(iter(own), ""))
    return out


def plain(text):
    """The characters of a `c` attribute; html.unescape would change U+0000 and U+0080-009F."""
    named = {"lt": "<", "gt": ">", "amp": "&", "quot": '"', "apos": "'"}
    return re.sub(r"&(?:#x([0-9a-f]+)|(\w+));", lambda m: chr(int(m[1], 16)) if m[1] else named[m[2]], text)


def shown(path):
    """CID -> the text of its span in a format 0 output of `txt_cids.py`."""
    out, cid = {}, None
    for line in path.read_text("utf-8", "replace").splitlines():
        if m := re.match(r'<span bbox="(-?\d+) (-?\d+) ', line):
            cid = (int(m[2]) - 18) // 14 * 50 + (int(m[1]) - 18) // 14
            out[cid] = ""
        elif m := re.match(r'<char bbox="[^"]*" c="(.*)"/>', line):
            out[cid] += plain(m[1])
    return {k: v.encode("utf-16-be", "surrogatepass").decode("utf-16-be", "replace") for k, v in out.items()}


def compare(folder, outputs):
    legacy = {"GB1": ("GBK-EUC-H", "gbk"), "CNS1": ("ETen-B5-H", "big5"), "Japan1": ("90ms-RKSJ-H", "cp932"),
              "Korea1": ("KSCms-UHC-H", "cp949")}
    kinds = [("radical", 0x2E80, 0x2FDF), ("private", 0xE000, 0xF8FF)]
    for ordering, (name, codec) in legacy.items():
        gs, new = shown(outputs / f"cids_{ordering}.out"), table(folder, ordering)
        text = [new[c] or chr(c) if c < len(new) else chr(c) for c in range(len(gs))]
        row = collections.Counter(cids=len(gs), equal=sum(text[c] == gs[c] for c in gs),
                                  number_shown=sum(gs[c] == chr(c) != text[c] for c in gs),
                                  none_new=sum(not t for t in new), several_characters=sum(len(t) > 1 for t in new))
        for kind, lo, hi in kinds:
            row[f"{kind}_gs"] = sum(any(lo <= ord(x) <= hi for x in gs[c]) for c in gs)
            row[f"{kind}_new"] = sum(any(lo <= ord(x) <= hi for x in t) for t in text)
        for (size, code), cid in cmap(name).items():
            try:
                char = code.to_bytes(size).decode(codec)
            except UnicodeDecodeError:
                continue
            row[f"{codec}_codes"] += 1
            row[f"{codec}_gs"] += gs[cid] == char
            row[f"{codec}_new"] += text[cid] == char
        print(ordering, *(f"{k}={v}" for k, v in row.items()), sep="\t")


if __name__ == "__main__":
    if sys.argv[1] == "--compare":
        compare(pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]))
        sys.exit()
    source, target = map(pathlib.Path, sys.argv[1:3])
    data, index = b"", []
    for ordering in UNI:
        texts = table(source, ordering)
        part = "".join(t + "\n" for t in texts).encode()
        index.append(f"{ordering} {len(data)} {len(part)} {len(texts)} {hashlib.sha256(part).hexdigest()}\n")
        data += part
    target.mkdir(parents=True, exist_ok=True)
    (target / "cid2text.txt").write_bytes(data)
    (target / "index.txt").write_text("".join(index))
