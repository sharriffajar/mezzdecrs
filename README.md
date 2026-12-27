# mezzdecrs

**Pure-Rust Mezzanine Video Decoders (ProRes / DNxHD / FFV1)**

Pure-Rust lossless and mezzanine video decoders targeting Apple ProRes 422, Avid DNxHD/DNxHR, and FFV1 v3 parity with bounds-checked slice decoding, `#![forbid(unsafe_code)]` in core and facade, and zero external crate dependencies.

- **FFmpeg Map Target:** `vdec-mezzanine` (`libavcodec/proresdec2.c, dnxhddec.c, ffv1dec.c`)
- **Target SONAME:** `libmezzdec.so.0`
- **License:** MIT OR Apache-2.0

## Workspace Crates

| Crate | Purpose | Safety |
|---|---|---|
| `mezzdecrs-core` | Pure-Rust ProRes 422, DNxHD/DNxHR, FFV1 v3 decoders, static 8x8 IDCT-II, slicing-by-8 CRC-32 | `#![forbid(unsafe_code)]`, zero deps |
| `mezzdecrs` | Safe Rust public facade re-exporting `mezzdecrs-core` | `#![forbid(unsafe_code)]`, zero deps |
| `mezzdecrs-capi` | Quarantined C ABI (`libmezzdec.so.0`) with `catch_unwind` and null/bounds guards | Hardened + fuzz/truncation sweep |
| `mezzdecrs-diff-test` | Real-corpus verification against FFmpeg 6.1.1 and pure-Rust FFV1 v3 round-trip benchmark | CLI harness (`publish = false`) |
| `mezzdecrs-web` | Zero-dependency `wasm32-unknown-unknown` frame inspector (`web/mezzdecrs_web.wasm`, 69 KB) | Browser UI (`web/index.html`) |

## Codec Coverage

- **ProRes 422 (`icpf`)**: Container, frame header, picture header, slice table parser, Rice/exp-Golomb DC/AC VLC decoding, inverse progressive zigzag scan, dequantization, static precomputed orthonormal 8x8 Type-II IDCT, reusable per-slice scratch buffers, planar YUV422p10 (`Vec<u16>`) and u8/RGB24 helpers.
- **DNxHD / DNxHR (`0x00000280`)**: Frame header parser, CID lookup table (DNxHD 1235..1260 and DNxHR 1270..1274), profile/bit-depth/chroma detection, slice offset table parser, bounded 8x8 VLC/AC decoding scaffold with inverse DCT and slice assembly.
- **FFV1 v3**: Configuration record CRC-32/IEEE validator (matching `av_crc(AV_CRC_32_IEEE, 0, buf, len)`), binary `RangeDecoder` and `Golomb-Rice` decoder matching `mezzaniners`, median predictor inverse, multi-slice footer parsing and per-slice CRC-32 verification.

## Verification Results (256x128 Release Build)

| Corpus | FFV1 v3 RangeCoder | FFV1 v3 Golomb-Rice | ProRes 422 (`prores_ks`) | DNxHR SQ (`dnxhd`) |
|---|---|---|---|---|
| `mandelbrot` | MAE=0.0000, PSNR=inf, 588.6 FPS | MAE=0.0000, PSNR=inf, 1370.5 FPS | 16 slices, 535.6 FPS | CID 1273, 8 slices, 4821.3 FPS |
| `testsrc2` | MAE=0.0000, PSNR=inf, 1190.4 FPS | MAE=0.0000, PSNR=inf, 1637.1 FPS | 16 slices, 658.4 FPS | CID 1273, 8 slices, 5082.5 FPS |
| `rustren-showreel.mp4` | MAE=0.0000, PSNR=inf, 840.5 FPS | MAE=0.0000, PSNR=inf, 1754.3 FPS | 16 slices, 597.3 FPS | CID 1273, 8 slices, 4174.0 FPS |

## Quick Commands

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p mezzdecrs-capi
cargo run --release -p mezzdecrs-diff-test
cargo build --release --target wasm32-unknown-unknown -p mezzdecrs-web
```
