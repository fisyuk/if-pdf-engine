# Font fixtures

Derivatives of Liberation Sans 2.1.5 (SIL OFL 1.1, text — `OFL.txt`) for the
text rules (own scenes). Written by a script
(fontTools 4.55.3 in a venv, `python3 -I`); the output is reproducible byte for byte, sums —
`SHA256SUMS`. Names — `PdfeTest…`, without the Reserved Font Names 'Liberation',
'Arimo', 'Tinos', 'Cousine'; `tricky.ttf` has the family `DFKaiShu` from the list
of FreeType's 'tricky' fonts.

| File | What |
|---|---|
| `pdfetest-sans.ttf` | subset of Liberation Sans (ASCII, Latin-1, €, Cyrillic) with bytecode |
| `lib30.ttf`, `lib31.ttf`, `lib10.ttf` | only cmap (3,0) (F020…F07E and 0x42 → Z), only (3,1), only (1,0) |
| `libpost.ttf` | the glyph 'A' is named `myglyph` in `post` |
| `f1-nobytecode.ttf`, `f2-prep7.ttf`, `f3-prep8.ttf` | no bytecode; `prep` of 7 and 8 bytes |
| `e15-glyph-0x28.ttf`, `e15-glyph-pop.ttf`, `e15-prep-0x28.ttf` | bytecode errors in the glyph 'o' and in `prep` |
| `tricky.ttf` | a 'tricky' TrueType |
| `nocmap.ttf`, `nohmtx.ttf`, `noloca.ttf`, `fewhmetrics.ttf` | no `cmap`; no `hhea`/`hmtx`; no `loca`; `numberOfHMetrics` < `numGlyphs` |
| `dots.ttf` | no bytecode; the glyph 'A' is 4,000 one-point contours on a 100 × 40 grid with step 10 (a text clipping bomb) |
| `t1.pfb`, `t1-matrix.pfb` | Type 1: built-in encoding 65 → B, no 'Q', glyphs `Zhe` and `uni00c0`; FontMatrix 0.001 and [0.0005 0 0.0001 0.0005 0 0] |
| `t1-dagger.pfb` | Type 1: glyphs `A` and `dagger`, built-in encoding 0x41 → A, 0xB2 → dagger |
| `cff-nomatrix.cff`, `type1c-2048.cff` | bare CFF without FontMatrix; Type1C with FontMatrix 1/2048 |
| `cid-fdarray.cff` | CID-keyed CFF without FontMatrix in the Top DICT, FDArray of two dictionaries; CID = GID of Liberation Sans |
| `otf-cff.otf`, `otf-cid.otf` | OpenType-CFF with the same CFFs |
