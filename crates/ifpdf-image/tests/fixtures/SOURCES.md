# Sources of the test files

The files here were made for the engine's tests by the project's scripts, except the
JBIG2 streams `generic_*.jb2`, which come from hayro-jbig2, and `sym_*`, which come from SerenityOS. Tools named below are
outside programs that only wrote or measured the files.

| Files | How they were made |
|---|---|
| `K12.ccitt`–`K21.ccitt`, `M6.*.ccitt` | CCITT streams of synthetic bilevel patterns: an uncompressed TIFF written by the project's scripts, compressed by `tiffcp` (libtiff); `M6.damaged*` from a stream with broken rows written by the scripts |
| `k0_*.ccitt`, `k2_*.ccitt` | Group 3 streams of the pattern of `K12` (`k0_wide`, `k0_only1w`: 8 equal rows of 2,550 pixels) with EOL patterns placed as the name says (`k0_cut` ends inside row 5, `k2_bad` has a code of no table for row 3), written by the project's scripts |
| `ccitt.tsv`, `ccitt_align.tsv` | rows of Ghostscript 10.08.0 output (`tiffsep`, 72 dpi) for the CCITT streams |
| `K22.jb2`–`K26.jb2`, `K26.globals` | JBIG2 segments (page information, immediate generic region with MMR) written by the project's scripts; the MMR data by `tiffcp -c g4` |
| `jbig2k.tsv` | rows of Ghostscript 10.08.0 output for `K22`–`K26` |
| `generic_*.jb2` | the test streams of hayro-jbig2 at https://github.com/LaurenzV/hayro/tree/3f3825c3e50bb41ed6ec6c3f4b6007978bd13def/hayro-jbig2/tests/streams, without the file header and the segments of types 49–51 (the embedded organization of a PDF stream) |
| `sym_*.jb2`, `sym_symbol-global.globals` | the image data and the `/JBIG2Globals` of `bitmap-<name>.pdf` of the PDFium test corpus, https://pdfium.googlesource.com/pdfium_tests/+/refs/heads/main/third_party/jbig2/ (2026-12-28), which holds the JBIG2 tests of SerenityOS (revision df40f5b88efb3f582, https://github.com/SerenityOS/serenity/tree/master/Tests/LibGfx/test-inputs/jbig2/json) as PDF files; the bytes are unchanged; BSD-2-Clause (`THIRD-PARTY-LICENSES.md`) |
| `jbig2.tsv` | Ghostscript 10.08.0 rasters of those streams |
| `m11.tsv` | Ghostscript 10.08.0 rasters of synthetic images with `/Interpolate` (seed 1717) |
| `rev.tsv` | Ghostscript 10.08.0 rasters of synthetic review cases |
| `dct_scans600.jpg` | a 16 × 16 grey progressive JPEG by `cjpeg -progressive` (libjpeg-turbo 3.2.1), its last scan repeated 600 times by the scripts |
| `alpha_first_equiv.jp2` | the grey component of `alpha_first_cdef.jp2` of the `ifpdf-jpx` test files, encoded alone without loss by `opj_compress` (OpenJPEG) |
| `pclr_rgb12v.jp2` | `pclr_rgb12.jp2` of the `ifpdf-jpx` test files with one palette value lowered to fit its 10-bit precision, written by the scripts |
| `gray12.gray16`, `pclr_rgb12v.rgb16` | raw 16-bit samples computed by the scripts from `gray12.jp2` and `pclr_rgb12v.jp2` |
| `prec3_cmyk.jp2`, `prec5_cmyk.jp2`, `prec_mix_pclr.jp2` | JPEG 2000 CMYK with 3-bit, 5-bit and mixed precision: code streams by `opj_compress` (OpenJPEG) from raw samples, JP2 boxes by the scripts |
| `downsample/*.fix`, `downsample/auto*.txt` | Ghostscript 10.08.0 `pdfwrite` output for synthetic images; the header of each file holds the command and the input hash; written by `examples/gs_fixtures.rs` of this crate |
| `tiles_1.jp2`, `tiles_2.jp2`, `tiles_64.jp2` | a P5 file `g.pgm` of samples (x / 2) mod 256, 512 x 256 for the first two and 128 x 128 for the last, by `opj_compress -i g.pgm -o <file>` (OpenJPEG) with nothing more, with `-t 256,256` and with `-t 16,16 -n 2` |
| `blocks_4.jp2` | raw gray samples x / 2, 512 x 512, by `opj_compress -i ramp.raw -o <file> -F 512,512,1,8,u -b 4,4` (OpenJPEG): code blocks of 4 x 4 |
| `precincts_32.jp2` | the same samples with `-c [32,32]` in place of `-b 4,4`: precincts of 32 x 32 and below |
| `alpha16.jp2`, `alpha_palette.jp2`, `sycc_plain.jp2`, `sycc_premultiplied.jp2` | JPEG 2000 of 8 x 6 samples with an opacity channel: closed formulas of a script of the project, code streams by `opj_compress` (OpenJPEG), JP2 boxes by the script |
| `alpha_small_of_32.jp2` | JPEG 2000 of 512 x 512 samples, 32 components of 8 bits, the last one the opacity, subsampled 8 x 8; every sample 128; made as the row above |
