//! Pure-Rust Mezzanine Video Decoders (`vdec-mezzanine`).
//!
//! Zero external dependencies and `#![forbid(unsafe_code)]`.
//! Supports Apple ProRes 422 (`icpf`), Avid DNxHD/DNxHR (`0x00000280`),
//! and FFV1 v3 (`RangeCoder` and `Golomb-Rice`).

#![forbid(unsafe_code)]

pub mod bitstream;
pub mod dnxhd;
pub mod ffv1;
pub mod prores;

/// Crate version string.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// NVM Lab FFmpeg map target node ID.
pub const MAP_ID: &str = "vdec-mezzanine";

/// Errors returned by mezzanine decoders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Input packet was shorter than required.
    TruncatedInput { expected: usize, actual: usize },
    /// Frame dimensions were zero or unsupported.
    InvalidDimensions,
    /// Codec container signature did not match.
    InvalidSignature(&'static str),
    /// Checksum mismatch on header or slice.
    CrcMismatch { expected: u32, actual: u32 },
    /// Bitstream violated codec framing or bounds invariants.
    MalformedBitstream(&'static str),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TruncatedInput { expected, actual } => {
                write!(f, "truncated input: expected {expected} bytes, got {actual}")
            }
            Self::InvalidDimensions => write!(f, "invalid frame dimensions"),
            Self::InvalidSignature(msg) => write!(f, "invalid signature: {msg}"),
            Self::CrcMismatch { expected, actual } => {
                write!(f, "CRC mismatch: expected 0x{expected:08X}, got 0x{actual:08X}")
            }
            Self::MalformedBitstream(msg) => write!(f, "malformed bitstream: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

/// Decoded chroma subsampling and bit depth format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromaFormat {
    /// 4:2:0 planar 8-bit stored in `u16` (0..=255).
    Yuv420p8,
    /// 4:2:2 planar 8-bit stored in `u16` (0..=255).
    Yuv422p8,
    /// 4:2:2 planar 10-bit stored in `u16` (0..=1023).
    Yuv422p10,
    /// 4:4:4 planar 8-bit stored in `u16` (0..=255).
    Yuv444p8,
}

/// Decoded planar YUV frame returned by all `mezzdecrs` decoders.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub chroma: ChromaFormat,
    pub y: Vec<u16>,
    pub u: Vec<u16>,
    pub v: Vec<u16>,
    pub slice_count: usize,
}

impl DecodedFrame {
    /// Converts planar YUV planes down to 8-bit `Vec<u8>` tuples `(y, u, v)`.
    pub fn to_yuv8(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let shift = if matches!(self.chroma, ChromaFormat::Yuv422p10) {
            2
        } else {
            0
        };
        let y = self.y.iter().map(|&s| (s >> shift).min(255) as u8).collect();
        let u = self.u.iter().map(|&s| (s >> shift).min(255) as u8).collect();
        let v = self.v.iter().map(|&s| (s >> shift).min(255) as u8).collect();
        (y, u, v)
    }

    /// Converts the decoded frame to packed RGB24 (BT.601 limited range helper for previews).
    pub fn to_rgb24(&self) -> Vec<u8> {
        let w = self.width as usize;
        let h = self.height as usize;
        let shift = if matches!(self.chroma, ChromaFormat::Yuv422p10) {
            2
        } else {
            0
        };
        let (cw, ch_shift, cv_shift) = match self.chroma {
            ChromaFormat::Yuv420p8 => (w.div_ceil(2), 1, 1),
            ChromaFormat::Yuv422p8 | ChromaFormat::Yuv422p10 => (w.div_ceil(2), 1, 0),
            ChromaFormat::Yuv444p8 => (w, 0, 0),
        };
        let mut rgb = vec![0u8; w * h * 3];
        for y in 0..h {
            let cy = y >> cv_shift;
            for x in 0..w {
                let cx = x >> ch_shift;
                let c_idx = (cy.min(h.saturating_sub(1)) * cw + cx.min(cw.saturating_sub(1)))
                    .min(self.u.len().saturating_sub(1));
                let yv = i32::from(self.y[y * w + x] >> shift);
                let uv = i32::from(self.u.get(c_idx).copied().unwrap_or(512) >> shift) - 128;
                let vv = i32::from(self.v.get(c_idx).copied().unwrap_or(512) >> shift) - 128;

                let r = (yv + ((359 * vv) >> 8)).clamp(0, 255) as u8;
                let g = (yv - ((88 * uv + 183 * vv) >> 8)).clamp(0, 255) as u8;
                let b = (yv + ((454 * uv) >> 8)).clamp(0, 255) as u8;

                let o = (y * w + x) * 3;
                rgb[o] = r;
                rgb[o + 1] = g;
                rgb[o + 2] = b;
            }
        }
        rgb
    }
}

/// Identifies codec container magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DetectedCodec {
    Unknown = 0,
    ProRes = 1,
    Dnxhd = 2,
    Ffv1 = 3,
}

/// Probes the leading bytes of a packet to identify ProRes (`icpf`) or DNxHD (`0x00000280`).
pub fn probe_codec(data: &[u8]) -> DetectedCodec {
    if data.len() >= 8 && &data[4..8] == b"icpf" {
        DetectedCodec::ProRes
    } else if data.len() >= 4 && data[0..4] == dnxhd::DNXHD_SIGNATURE {
        DetectedCodec::Dnxhd
    } else {
        DetectedCodec::Unknown
    }
}
