//! Safe Rust facade for `mezzdecrs` (`vdec-mezzanine`).

#![forbid(unsafe_code)]

pub use mezzdecrs_core::{
    bitstream, dnxhd, ffv1, probe_codec, prores, ChromaFormat, DecodedFrame, DetectedCodec, Error,
    MAP_ID, VERSION,
};
