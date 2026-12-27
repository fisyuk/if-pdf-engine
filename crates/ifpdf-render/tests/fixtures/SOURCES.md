# Sources of the test files

The files here were made for the engine's tests by the project's scripts.

| Files | How they were made |
|---|---|
| `dct_*.jpg` | progressive, arithmetic-coded, restart-interval and RGB-without-YCbCr JPEG files of a smooth synthetic pattern with deterministic noise, compressed by `cjpeg` (libjpeg-turbo) |
| `jpx_sycc_2x1.jp2` | a lossless 2 × 1 JP2 with `colr` 18 (sYCC): Y 128 128, Cb 128 64, Cr 255 192, encoded by `opj_compress -F 2,1,3,8,u -n 1 -mct 0` (OpenJPEG) and wrapped in JP2 boxes by a script |
| `jpx_gray8_8192x4096.jp2` | an 8192 × 4096 8-bit grey image, every sample 128, encoded by `opj_compress` (OpenJPEG) with its defaults |
| `jpx_cmyk_alpha.jp2`, `jpx_cmyk_premultiplied.jp2`, `jpx_rgb_alpha.jp2`, `jpx_index_alpha.jp2`, `jpx_gray_alpha_8192x4096.jp2` | lossless JPEG 2000 images with an opacity channel: closed formulas of a script of the project, code streams by `opj_compress` (OpenJPEG), JP2 boxes by the script |
| `s173_p2/*.pdf` | synthetic PDF scenes of text painted with patterns, written by the scripts |
| `s173_p3/*.pdf` | synthetic PDF scenes of forms without `/Resources`, written by the scripts |
