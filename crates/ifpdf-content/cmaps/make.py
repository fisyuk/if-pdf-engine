"""Blob of predefined CMaps: 141 files of `cmap-resources` of four ROS in one brotli stream.

    python3 -I make.py <unpacked cmap-resources> <output folder>

Takes `Adobe-{CNS1,GB1,Japan1,Korea1}-<N>/CMap/*` except `Adobe-<ROS>-<N>` (mappings of
supplements, not found in PDF); the engine keeps `Identity-H`/`-V` itself. Order: by ROS (CNS1, GB1, Japan1, Korea1), within it by name: this compresses better.
Writes `cmaps.br` (CLI `brotli -q 11 -w 24`, version in `UPSTREAM`) and `index.txt`
('name offset length SHA-256' per file, the offset is in the unpacked blob).
"""
import hashlib
import pathlib
import subprocess
import sys

root, out = (pathlib.Path(a) for a in sys.argv[1:3])
files = {}
for ros in ("CNS1", "GB1", "Japan1", "Korea1"):
    for d in sorted(root.glob("Adobe-%s-*" % ros)):
        for p in sorted((d / "CMap").iterdir()):
            if p.is_file() and not p.name.startswith("Adobe-"):
                if p.name in files:
                    raise SystemExit("duplicate name: " + p.name)
                files[p.name] = p.read_bytes()
blob = bytearray()
lines = []
for name in files:
    data = files[name]
    lines.append("%s %d %d %s\n" % (name, len(blob), len(data), hashlib.sha256(data).hexdigest()))
    blob += data
raw = out / "cmaps.raw"
raw.write_bytes(bytes(blob))
subprocess.run(["brotli", "-q", "11", "-w", "24", "-f", "-o", str(out / "cmaps.br"), str(raw)], check=True)
raw.unlink()
(out / "index.txt").write_text("".join(lines))
print(len(files), "files,", len(blob), "bytes; compressed", (out / "cmaps.br").stat().st_size)
