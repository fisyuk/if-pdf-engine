# Sources of the test files

`index3.jp2` was made for the engine's tests: 16 × 16 raw samples of 3 bits, the value
`(x / 2 + y) mod 8` (integer division), encoded without loss by `opj_compress` (OpenJPEG)
with `-F 16,16,1,3,u -n 3`.
