# Data of `ifpdf-pdfa`

| File | Source | SHA-256 |
|---|---|---|
| `glyphlist.txt` | Adobe Glyph List, byte for byte from `crates/ifpdf-font/fonts/agl/glyphlist.txt` at commit `75a87e4e8` (upstream `https://github.com/adobe-type-tools/agl-aglfn`, commit `4036a9ca80a62f64f9de4f7321a9a045ad0ecfd6`); BSD-3-Clause, `glyphlist-LICENSE.md` | `a3b2f61ced9f3644cc0d4ecde5c59df34ca286c689d9484a43a710a81c466789` |
| `glyphlist-LICENSE.md` | `crates/ifpdf-font/fonts/agl/LICENSE.md` at commit `75a87e4e8`, byte for byte | `58147d341e7a34aa2196862395a34d2fd95716c41d5ed26efb59ab0e12f92089` |
| `latin.txt` | Glyph names of the standard Latin character set, ISO 32000-1:2008, Annex D, D.2; generated from the standard by a script | `508133c4d7658d18a221dc3123767bc0315b654956057bfba5baca2f25caac75` |
| `symbol.txt` | Glyph names of the Symbol character set, ISO 32000-1:2008, Annex D, D.5; generated from the standard by a script | `81b6085511ab659a5acc438588cc9b57ea63bd58fd74391b63a5a64f4c798456` |

Used by the ToUnicode rules of levels A and U: ISO 19005-2, 6.2.11.7.2 exempts Type 1 and Type 3 fonts whose glyph names are in the Adobe Glyph List or the Symbol set; ISO 19005-1, 6.3.8 exempts Type 1 fonts whose names are in the standard Latin set or the Symbol set.
