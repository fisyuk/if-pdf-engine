# Sources of the test files

The files here were made for the engine's tests by the project's scripts: synthetic raw
samples, code streams encoded from them by `opj_compress` (OpenJPEG), and JP2 boxes
(ITU-T T.800, Annex I) written by the scripts around the code streams. `gray8_raw.j2k`
is a bare code stream without boxes.

`jp2h.tsv` is the reference: for each file, what the OpenJPEG library (`libopenjp2`
2.5.4) reads and decodes (colour space, profile, components and a hash of their
samples), written by a small C program of the project.

`component/` holds two images of 48 x 40, four components of 8 bits, whose sample of component c is
(x (c + 2) + y (5 - c) + 40 c) mod 256, one component after another in `rgba.raw`; the first three go
through the component transform:

    opj_compress -i rgba.raw -o rgba_rct_tiles.jp2 -F 48,40,4,8,u -mct 1 -t 32,32 -n 3
    opj_compress -i rgba.raw -o rgba_ict.jp2 -F 48,40,4,8,u -mct 1 -I -r 4 -n 3
