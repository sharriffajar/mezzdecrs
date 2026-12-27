# mezzdecrs Roadmap

Target node: `vdec-mezzanine` (`libavcodec/proresdec2.c, dnxhddec.c, ffv1dec.c`).

## Completed

- `mezzdecrs-core` (`#![forbid(unsafe_code)]`, zero external crates):
  - Slicing-by-8 CRC-32/IEEE and FFV1 CRC-32 (`bitstream.rs`)
  - ProRes 422 `icpf` header, picture header, slice table, Rice/exp-Golomb VLC, inverse scan, dequantization, static 8x8 orthonormal IDCT-II, planar YUV422p10 output (`prores.rs`)
  - DNxHD / DNxHR `0x00000280` header parser, CID table, slice offset table, bounded 8x8 VLC/AC decoding scaffold + IDCT + slice assembly (`dnxhd.rs`)
  - FFV1 v3 configuration record CRC validator, binary `RangeDecoder`, `Golomb-Rice` decoder, median predictor inverse, multi-slice CRC-verified decoding matching `mezzaniners` bit-for-bit (`ffv1.rs`)
- `mezzdecrs-capi` (`libmezzdec.so.0`):
  - Clean C ABI with `SONAME libmezzdec.so.0`, locked symbols (`docs/abi_symbols_lock.txt`), clean `DT_NEEDED` (`libgcc_s.so.1`, `libc.so.6`, `ld-linux-x86-64.so.2`)
  - `catch_unwind`, null/bounds guards, and fuzz/truncated packet safety sweep in `tests/hardening.rs`
- `mezzdecrs-diff-test`:
  - Real-corpus verification against FFmpeg 6.1.1 (`mandelbrot`, `testsrc2`, `rustren-showreel.mp4`) and pure-Rust FFV1 v3 lossless round-trip benchmarks
- `mezzdecrs-web` & `web/`:
  - Zero-dependency `wasm32-unknown-unknown` frame inspector (`web/mezzdecrs_web.wasm`, 69 KB) with obsidian `#070709` UI
- `.github/workflows/ci.yml`:
  - Tests, clippy `-D warnings`, release `libmezzdec.so.0` SONAME/`DT_NEEDED`/ABI lock check, FFmpeg diff-test, and WASM build

## Next Steps

- Full `libavcodec/proresdec2.c` bit-exact AC VLC parity for `prores_ks` (`Lavc`) streams (current decoder handles `icpf` framing, slice headers, DC/AC decode, and IDCT cleanly; exact AC codebook interleave matching `prores_ks` is next).
- Full DNxHD/DNxHR AC/DC VLC Huffman table parity (`libavcodec/dnxhddata.c`).
- Full FFmpeg RFC 9043 `ffv1enc` multi-context range coder parity alongside the existing `mezzaniners` bit-exact lossless decoder.
