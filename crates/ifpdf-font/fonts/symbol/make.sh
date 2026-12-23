#!/bin/bash
# Build of the substitution fonts for the non-embedded Symbol and ZapfDingbats:
# PDFESymbol-Regular.pfa, PDFEDingbats-Regular.pfa. A preparation tool, not part of the engine
# build: fontTools 4.60.1 (MIT) — in a venv outside the repository.
#
#   make.sh <venv> <downloads> <working folder> [<output folder>]
#
# venv:      python3 -m venv <venv> && <venv>/bin/pip install fonttools==4.60.1
# downloads: dejavu-fonts-ttf-2.37.tar.bz2, Symbol.afm, ZapfDingbats.afm, MustRead.html —
#            addresses and sums in UPSTREAM. AGL glyphlist.txt, zapfdingbats.txt — from
#            crates/ifpdf-content/fonts/agl/.
# Output (by default the folder of this script): two .pfa, LICENSE, Symbol.afm, ZapfDingbats.afm,
# MustRead.html (byte for byte), SHA256SUMS.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
V=$1; D=$2; W=$3; OUT=${4:-$HERE}
PY="$V/bin/python -I"
check() { [ "$(shasum -a 256 "$1" | cut -d' ' -f1)" = "$2" ] || { echo "SHA-256 mismatch: $1" >&2; exit 1; }; }
check "$D/dejavu-fonts-ttf-2.37.tar.bz2" fa9ca4d13871dd122f61258a80d01751d603b4d3ee14095d65453b4e846e17d7
check "$D/Symbol.afm" 13eeef80def2f9a8d3a31a980731376823e8b48340ff3891ffc1cc0299c0b4fe
check "$D/ZapfDingbats.afm" d3e7b9f6366ab0df06acbb217c8586c5962ff2efbd4e1b5566c7eaf5b745dd41
check "$D/MustRead.html" b226bfc00e1b8b8a80c7b3cfbbc322d13b4b0401f94cdeafdd93b2210ad802eb
( cd "$HERE/../../../ifpdf-content/fonts/agl" && shasum -a 256 -c --quiet SHA256SUMS )
[ "$($PY -c 'import fontTools; print(fontTools.version)')" = 4.60.1 ] || { echo "fontTools 4.60.1 is needed" >&2; exit 1; }
mkdir -p "$W" "$OUT"
tar -xjf "$D/dejavu-fonts-ttf-2.37.tar.bz2" -C "$W" \
  dejavu-fonts-ttf-2.37/ttf/DejaVuSans.ttf dejavu-fonts-ttf-2.37/LICENSE
TTF=$W/dejavu-fonts-ttf-2.37/ttf/DejaVuSans.ttf
LIC=$W/dejavu-fonts-ttf-2.37/LICENSE
check "$TTF" 7da195a74c55bef988d0d48f9508bd5d849425c1770dba5d7bfc6ce9ed848954
check "$LIC" 7a083b136e64d064794c3419751e5c7dd10d2f64c108fe5ba161eae5e5958a93
for f in Symbol.afm ZapfDingbats.afm MustRead.html; do
  [ "$D/$f" -ef "$OUT/$f" ] || cp "$D/$f" "$OUT/$f"
done
cp "$LIC" "$OUT/LICENSE"
$PY "$HERE/build.py" "$TTF" "$LIC" "$HERE/.." "$HERE/../../src/encodings.rs" "$OUT"
( cd "$OUT" && shasum -a 256 PDFESymbol-Regular.pfa PDFEDingbats-Regular.pfa LICENSE \
  Symbol.afm ZapfDingbats.afm MustRead.html ) > "$W/SHA256SUMS"
cp "$W/SHA256SUMS" "$OUT/SHA256SUMS"
