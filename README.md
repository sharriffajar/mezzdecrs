# mezzdecrs

**Pure-Rust Mezzanine Video Decoders (ProRes / DNxHD / FFV1)**

Pure-Rust lossless and mezzanine video decoders targeting Apple ProRes 422, Avid DNxHD/DNxHR, and FFV1 v3 parity with bounds-checked slice decoding, `#![forbid(unsafe_code)]` in core and facade, and zero external crate dependencies.

- **FFmpeg Map Target:** `vdec-mezzanine` (`libavcodec/proresdec2.c, dnxhddec.c, ffv1dec.c`)
- **Target SONAME:** `libmezzdec.so.0`
- **License:** MIT OR Apache-2.0

## Workspace Crates

| Crate | Purpose | Safety |
|---|---|---|
| `mezzdecrs-core` | Pure-Rust ProRes 422, DNxHD/DNxHR, FFV1 v3 decoders, even/odd-symmetry static 8x8 IDCT-II, slicing-by-8 CRC-32 | `#![forbid(unsafe_code)]`, zero deps |
| `mezzdecrs` | Safe Rust public facade re-exporting `mezzdecrs-core` | `#![forbid(unsafe_code)]`, zero deps |
| `mezzdecrs-capi` | Quarantined C ABI (`libmezzdec.so.0`) with `catch_unwind` and null/bounds guards | Hardened + 5,000-case fuzz sweep |
| `mezzdecrs-diff-test` | Real-corpus verification against FFmpeg 6.1.1 (256x128 to 1080p) and pure-Rust FFV1 v3 round-trip benchmark | CLI harness (`publish = false`) |
| `mezzdecrs-web` | Zero-dependency `wasm32-unknown-unknown` frame inspector (`web/mezzdecrs_web.wasm`, 69 KB) | Browser UI (`web/index.html`) |

## Codec Coverage

- **ProRes 422 (`icpf`)**: Container, frame header, picture header, slice table parser, Rice/exp-Golomb DC/AC VLC decoding, inverse progressive zigzag scan, dequantization, even/odd-symmetry static orthonormal 8x8 Type-II IDCT, reusable per-slice scratch buffers, planar YUV422p10 (`Vec<u16>`) and u8/RGB24 helpers. Dimension bounds capped at 16384x16384.
- **DNxHD / DNxHR (`0x00000280`)**: Frame header parser, CID lookup table (DNxHD 1235..1260 and DNxHR 1270..1274), profile/bit-depth/chroma detection, slice offset table parser, bounded 8x8 VLC/AC decoding scaffold with inverse DCT and slice assembly. Dimension bounds capped at 16384x16384.
- **FFV1 v3**: Configuration record CRC-32/IEEE validator (matching `av_crc(AV_CRC_32_IEEE, 0, buf, len)`), binary `RangeDecoder` and `Golomb-Rice` decoder matching `mezzaniners`, `split_at_mut` row-sliced median predictor inverse, multi-slice footer parsing and per-slice CRC-32 verification.

## Phase 2 & 3 Verification Results (Release Build)

5,000-case malformed/truncated packet fuzz sweep (`mezzdecrs-capi/tests/hardening.rs`): **0 panics**.

### Before vs After Optimization (256x128)

| Codec / Corpus | Before (Phase 1) | After (Phase 2 & 3) | Gain |
|---|---|---|---|
| ProRes 422 `mandelbrot` | 535.6 FPS | 743.4 FPS | +38.8% |
| ProRes 422 `testsrc2` | 658.4 FPS | 946.4 FPS | +43.7% |
| DNxHR SQ `mandelbrot` | 4821.3 FPS | 6266.8 FPS | +30.0% |
| DNxHR SQ `testsrc2` | 5082.5 FPS | 6724.2 FPS | +32.3% |
| DNxHR SQ `rustren-showreel.mp4` | 4174.0 FPS | 5830.9 FPS | +39.7% |
| FFV1 v3 Golomb-Rice `mandelbrot` | 1370.5 FPS | 1449.1 FPS | +5.7% |
| FFV1 v3 Golomb-Rice `rustren-showreel.mp4` | 1754.3 FPS | 2023.4 FPS | +15.3% |
| FFV1 v3 RangeCoder `rustren-showreel.mp4` | 840.5 FPS | 948.4 FPS | +12.8% |

### Multi-Resolution Corpus Summary

| Corpus | FFV1 v3 RangeCoder | FFV1 v3 Golomb-Rice | ProRes 422 (`prores_ks`) | DNxHR SQ (`dnxhd`) |
|---|---|---|---|---|
| `mandelbrot` 256x128 | MAE=0.0000, PSNR=inf, 590.3 FPS | MAE=0.0000, PSNR=inf, 1449.1 FPS | 16 slices, 743.4 FPS | CID 1273, 8 slices, Y PSNR=6.90 dB, 6266.8 FPS |
| `mandelbrot` 1280x720 | MAE=0.0000, PSNR=inf, 30.0 FPS | MAE=0.0000, PSNR=inf, 60.8 FPS | 450 slices, 29.9 FPS | CID 1273, 45 slices |
| `testsrc2` 256x128 | MAE=0.0000, PSNR=inf | MAE=0.0000, PSNR=inf | 16 slices, 946.4 FPS | CID 1273, 8 slices, Y PSNR=4.62 dB, 6724.2 FPS |
| `testsrc2` 1280x720 | MAE=0.0000, PSNR=inf, 41.7 FPS | MAE=0.0000, PSNR=inf, 54.6 FPS | 450 slices, 36.2 FPS | CID 1273, 45 slices, Y PSNR=5.17 dB, 91.0 FPS |
| `testsrc2` 1920x1080 | MAE=0.0000, PSNR=inf, 20.3 FPS | MAE=0.0000, PSNR=inf, 24.9 FPS | 1020 slices, 16.7 FPS | CID 1273, 64 slices, Y PSNR=5.18 dB, 35.7 FPS |
| `rgbtestsrc` 256x128 | MAE=0.0000, PSNR=inf, 1805.5 FPS | MAE=0.0000, PSNR=inf, 2273.7 FPS | 16 slices, 891.6 FPS | CID 1273, 8 slices, Y PSNR=1.90 dB, 6707.8 FPS |
| `rgbtestsrc` 1280x720 | MAE=0.0000, PSNR=inf, 61.2 FPS | MAE=0.0000, PSNR=inf, 72.3 FPS | 450 slices, 35.5 FPS | CID 1273, 45 slices, Y PSNR=1.89 dB, 126.1 FPS |
| `high-entropy-noise` 256x128 | MAE=0.0000, PSNR=inf, 155.3 FPS | MAE=0.0000, PSNR=inf, 492.8 FPS | n/a | n/a |
| `rustren-showreel.mp4` 256x128 | MAE=0.0000, PSNR=inf, 948.4 FPS | MAE=0.0000, PSNR=inf, 2023.4 FPS | 16 slices, 505.5 FPS | CID 1273, 8 slices, Y PSNR=1.23 dB, 5830.9 FPS |
| `rustren-showreel.mp4` 1280x720 | MAE=0.0000, PSNR=inf, 39.5 FPS | MAE=0.0000, PSNR=inf, 55.4 FPS | 450 slices, 28.7 FPS | CID 1273, 45 slices, Y PSNR=1.23 dB, 92.5 FPS |

## Known Accuracy Gaps

- **DNxHD / DNxHR**: Uses a bounded 8x8 VLC/AC decoding scaffold rather than full `libavcodec/dnxhddata.c` Huffman tables (measured Y PSNR vs FFmpeg 6.1.1 is 1.23 to 6.90 dB).
- **ProRes 422 (`prores_ks`)**: Parses `icpf` headers, picture headers, slice tables, DC/AC Rice/exp-Golomb streams, and IDCT cleanly up to 1080p; full `libavcodec/proresdec2.c` AC codebook interleave parity against `Lavc` (`prores_ks`) is the next milestone.

## Quick Commands

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p mezzdecrs-capi
cargo run --release -p mezzdecrs-diff-test
cargo build --release --target wasm32-unknown-unknown -p mezzdecrs-web
```
