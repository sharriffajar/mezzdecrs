# mezzdecrs

**Pure-Rust Mezzanine Video Decoders (ProRes / DNxHD / FFV1)**

Pure-Rust lossless and mezzanine video decoders targeting Apple ProRes 422, Avid DNxHD/DNxHR, and FFV1 v3 parity with bounds-checked slice decoding.

- **FFmpeg Map Target:** `vdec-mezzanine` (`libavcodec/proresdec2.c, dnxhddec.c, ffv1dec.c`)
- **Target SONAME:** `libmezzdec.so.0`
- **License:** MIT OR Apache-2.0
