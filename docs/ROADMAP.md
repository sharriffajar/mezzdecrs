# mezzdecrs Roadmap

Target node: `vdec-mezzanine` (`libavcodec/proresdec2.c, dnxhddec.c, ffv1dec.c`).

## Completed

- Phase 1: Pure-Rust `mezzdecrs-core`, facade, `libmezzdec.so.0` C ABI with locked symbols, `mezzdecrs-diff-test`, `mezzdecrs-web` (`web/mezzdecrs_web.wasm`, 69 KB), and `.github/workflows/ci.yml`.
- Phase 2 & 3 (Deepening, Hardening & Optimization):
  - Even/odd-symmetry static 8x8 Type-II IDCT (`idct_1d_8`), halving multiplies per 1D pass with zero intermediate allocations (+30% to +44% FPS on ProRes/DNxHR at 256x128).
  - Row-sliced `split_at_mut` FFV1 median predictor inverse eliminating inner-loop bounds checks (+6% to +15% FPS).
  - Tightened 16384x16384 dimension guards in ProRes and DNxHD header parsers.
  - Expanded `mezzdecrs-capi/tests/hardening.rs` to a 5,000-case malformed/truncated packet fuzz sweep across all 3 decoders (0 panics).
  - Expanded `mezzdecrs-diff-test` to 10 multi-resolution corpus cases (`mandelbrot`, `testsrc2`, `rgbtestsrc`, `high-entropy-noise`, `rustren-showreel.mp4`) up to 1920x1080 with honest PSNR/MAE reporting.

## Next Steps

- Full `libavcodec/proresdec2.c` bit-exact AC VLC parity for `prores_ks` (`Lavc`) streams.
- Full DNxHD/DNxHR AC/DC VLC Huffman table parity (`libavcodec/dnxhddata.c`) to close the 1.23 to 6.90 dB scaffold gap.
- Full FFmpeg RFC 9043 `ffv1enc` multi-context range coder parity alongside the existing `mezzaniners` bit-exact lossless decoder (MAE=0.0000, PSNR=inf).
