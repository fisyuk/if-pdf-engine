# qpdf fixtures

Six test files of the qpdf project, unchanged. Downloaded on 2026-11-24; in git as fixtures under the Apache-2.0 licence of qpdf. `sample-form.pdf` is not included: it embeds a subset of the Arial font (Monotype), which the Apache-2.0 licence of qpdf does not cover.

- Source: https://github.com/qpdf/qpdf, commit `4eba95899886e851cc41d76886483b347612f2a8`, folder `qpdf/qtest/qpdf/`.
- Licence: Apache-2.0 (https://api.github.com/repos/qpdf/qpdf/license; `README.md` of qpdf, section 'Copyright, License'; there is no separate reservation about the test files); a copy of the text is `LICENSE-APACHE` next to it (taken from `hayro-syntax` 0.9.0 without downloading, the licence text is the same).
- qpdf notice (Apache-2.0 §4(d)): https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/NOTICE.md checked: it concerns qpdf's library and its qtest test driver, not these six files.
- Copyright holder by `README.md` of qpdf: 2005–2021 Jay Berkenbilt, 2022–2026 Jay Berkenbilt and Manfred Holger.
- `.gitattributes` next to it (`*.pdf binary`): without it a clone with `core.autocrlf=true` changes the line endings, the xref offsets shift, and hayro silently repairs the file.

| File | Bytes | sha256 | URL |
|---|---|---|---|
| `bad-xref.pdf` | 819 | `5895dfedf978f600b12e29643617dbb111869b60526d957878e349571e1467d1` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/bad-xref.pdf |
| `damaged-stream.pdf` | 77635 | `91e119f2db2e9f738f696ddacea90498d460b0afda0fcdf71bb6281fc5085819` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/damaged-stream.pdf |
| `form-xobjects-some-resources1.pdf` | 4862 | `360d6901240cf766731c8c24faed8c5d159f83d9949c71500595f7f0c4b6ba67` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/form-xobjects-some-resources1.pdf |
| `hybrid-xref.pdf` | 16902 | `df1ae8b9cb2378aaeda6fdc11146dd37328737fd050941390d2c6bd188eea0e4` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/hybrid-xref.pdf |
| `incremental-1.pdf` | 1423 | `5f9c43d3f201d8e9ea77aa162bf4eb527c563f9db3626a736455e003cf5baaf3` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/incremental-1.pdf |
| `nested-form-xobjects.pdf` | 5487 | `4ff6786aec0e72f714ef3f3f84075ee94cad81b78efa4b310f7df9cb1096d78b` | https://github.com/qpdf/qpdf/blob/4eba95899886e851cc41d76886483b347612f2a8/qpdf/qtest/qpdf/nested-form-xobjects.pdf |
