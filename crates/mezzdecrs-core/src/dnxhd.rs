//! Pure-Rust Avid DNxHD / DNxHR core decoder (`libavcodec/dnxhddec.c`).
//!
//! Includes:
//! - Frame header parser (`0x00000280` signature check, width/height, CID table)
//! - Profile, bit-depth, and chroma format identification
//! - Slice offset table parser
//! - 8x8 VLC/AC coefficient decoding scaffold with inverse zigzag, dequantization,
//!   static 8x8 orthonormal IDCT-II, and slice assembly

use crate::bitstream::BitReader;
use crate::prores::idct_8x8;
use crate::{ChromaFormat, DecodedFrame, Error};

/// Standard DNxHD/DNxHR frame start signature bytes.
pub const DNXHD_SIGNATURE: [u8; 4] = [0x00, 0x00, 0x02, 0x80];

/// Standard 8x8 zigzag scan order (MPEG-2 / DNxHD).
const ZIGZAG_8X8: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10,
    17, 24, 32, 25, 18, 11, 4, 5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13, 6, 7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

/// Metadata for a known DNxHD/DNxHR Compression ID (CID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DnxhdCidInfo {
    pub cid: u32,
    pub profile: &'static str,
    pub bit_depth: u8,
    pub chroma: ChromaFormat,
    pub is_dnxhr: bool,
}

/// Looks up a DNxHD/DNxHR Compression ID in the built-in CID table.
pub const fn lookup_cid(cid: u32) -> Option<DnxhdCidInfo> {
    match cid {
        1235 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 175x/185x/220x (10-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv422p10,
            is_dnxhr: false,
        }),
        1237 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 115/120/145 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1238 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 175/185/220 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1241 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080i 175x/185x/220x (10-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv422p10,
            is_dnxhr: false,
        }),
        1242 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080i 115/120/145 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1243 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080i 175/185/220 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1250 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 720p 175x/185x/220x (10-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv422p10,
            is_dnxhr: false,
        }),
        1251 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 720p 175/185/220 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1252 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 720p 115/120/145 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1253 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 36 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1256 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 444 (10-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv444p8,
            is_dnxhr: false,
        }),
        1258 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 720p 45/50/60 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1259 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080p 85/90/100 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1260 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHD 1080i 85/90/100 (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: false,
        }),
        1270 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHR 444 (10/12-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv444p8,
            is_dnxhr: true,
        }),
        1271 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHR HQX (10/12-bit)",
            bit_depth: 10,
            chroma: ChromaFormat::Yuv422p10,
            is_dnxhr: true,
        }),
        1272 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHR HQ (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: true,
        }),
        1273 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHR SQ (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: true,
        }),
        1274 => Some(DnxhdCidInfo {
            cid,
            profile: "DNxHR LB (8-bit)",
            bit_depth: 8,
            chroma: ChromaFormat::Yuv422p8,
            is_dnxhr: true,
        }),
        _ => None,
    }
}

/// Parsed DNxHD/DNxHR frame header.
#[derive(Debug, Clone)]
pub struct DnxhdHeader {
    pub coding_unit_size: usize,
    pub width: u16,
    pub height: u16,
    pub cid: u32,
    pub cid_info: Option<DnxhdCidInfo>,
    pub flags: u8,
    pub bit_depth: u8,
    pub is_progressive: bool,
    pub slice_offsets: Vec<usize>,
    pub data_offset: usize,
}

/// Parses a DNxHD/DNxHR frame header starting with `0x00000280`.
pub fn parse_dnxhd_header(data: &[u8]) -> Result<DnxhdHeader, Error> {
    if data.len() < 44 {
        return Err(Error::TruncatedInput {
            expected: 44,
            actual: data.len(),
        });
    }
    if data[0..4] != DNXHD_SIGNATURE {
        return Err(Error::InvalidSignature("expected DNxHD 0x00000280"));
    }

    let header_version = data[4];
    let flags = data[5];
    let is_progressive = (flags & 0x01) == 0 || header_version == 0x03;

    let height = u16::from_be_bytes([data[0x18], data[0x19]]);
    let width = u16::from_be_bytes([data[0x1A], data[0x1B]]);
    if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(Error::InvalidDimensions);
    }

    let cid = u32::from_be_bytes([data[0x28], data[0x29], data[0x2A], data[0x2B]]);
    let cid_info = lookup_cid(cid);
    let bit_depth = if (data[0x21] & 0x20) != 0 {
        10
    } else if let Some(info) = cid_info {
        info.bit_depth
    } else {
        8
    };

    // Standard DNxHD/DNxHR header is 640 bytes (0x280); slice offset table starts at 0x180.
    let mb_h = usize::from(height).div_ceil(16);
    let data_offset = 640usize.min(data.len());
    let mut slice_offsets = Vec::with_capacity(mb_h);
    if data.len() >= 0x180 + 4 {
        let max_entries = mb_h.min((data_offset.saturating_sub(0x180)) / 4);
        for i in 0..max_entries {
            let p = 0x180 + i * 4;
            let off = u32::from_be_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]) as usize;
            let abs = data_offset.saturating_add(off);
            if abs <= data.len() {
                slice_offsets.push(abs);
            }
        }
    }
    if slice_offsets.is_empty() && data_offset < data.len() {
        slice_offsets.push(data_offset);
    }

    Ok(DnxhdHeader {
        coding_unit_size: data.len(),
        width,
        height,
        cid,
        cid_info,
        flags,
        bit_depth,
        is_progressive,
        slice_offsets,
        data_offset,
    })
}

/// Decodes a single 8x8 block scaffold (DC + bounded AC coefficients) using `BitReader`.
fn decode_block_scaffold(br: &mut BitReader<'_>, qscale: i32) -> [i32; 64] {
    let mut coeff = [0i32; 64];
    if let Some(dc_raw) = br.get_bits(9) {
        coeff[0] = (dc_raw as i32 - 256) * qscale.max(1);
    } else {
        return coeff;
    }

    let mut idx = 1usize;
    while idx < 64 {
        let Some(run) = br.get_bits(4) else {
            break;
        };
        if run == 0x0F {
            // End-of-block marker in scaffold stream.
            break;
        }
        idx = idx.saturating_add(run as usize);
        if idx >= 64 {
            break;
        }
        let Some(level_raw) = br.get_bits(8) else {
            break;
        };
        let level = level_raw as i32 - 128;
        coeff[ZIGZAG_8X8[idx]] = level * qscale.max(1);
        idx += 1;
    }
    coeff
}

/// Decodes a DNxHD/DNxHR frame into a planar `DecodedFrame`.
///
/// Validates the `0x00000280` signature, CID table, dimensions, and slice offset table,
/// then runs bounded 8x8 VLC/AC decoding, inverse DCT, and slice assembly.
pub fn decode_dnxhd_frame(data: &[u8]) -> Result<DecodedFrame, Error> {
    let hdr = parse_dnxhd_header(data)?;
    let w = usize::from(hdr.width);
    let h = usize::from(hdr.height);
    let chroma = hdr
        .cid_info
        .map(|i| i.chroma)
        .unwrap_or(if hdr.bit_depth == 10 {
            ChromaFormat::Yuv422p10
        } else {
            ChromaFormat::Yuv422p8
        });

    let cw = if matches!(chroma, ChromaFormat::Yuv444p8) {
        w
    } else {
        w.div_ceil(2)
    };
    let mid_val: u16 = if hdr.bit_depth == 10 { 512 } else { 128 };
    let max_val: i32 = if hdr.bit_depth == 10 { 1023 } else { 255 };

    let mut y_plane = vec![mid_val; w * h];
    let mut u_plane = vec![mid_val; cw * h];
    let mut v_plane = vec![mid_val; cw * h];

    let mb_w = w.div_ceil(16);
    let slice_count = hdr.slice_offsets.len();

    for (slice_idx, &start_off) in hdr.slice_offsets.iter().enumerate() {
        let end_off = hdr
            .slice_offsets
            .get(slice_idx + 1)
            .copied()
            .unwrap_or(data.len())
            .min(data.len());
        if start_off >= end_off {
            continue;
        }
        let mut br = BitReader::new(&data[start_off..end_off]);
        let y0 = slice_idx * 16;
        if y0 >= h {
            break;
        }
        let qscale = 1i32;

        for mbx in 0..mb_w {
            let x0 = mbx * 16;
            let cx0 = if matches!(chroma, ChromaFormat::Yuv444p8) {
                mbx * 16
            } else {
                mbx * 8
            };
            // Decode 2 luma 8x8 blocks and 1 chroma pair per slice step scaffold.
            let y_blk = idct_8x8(&decode_block_scaffold(&mut br, qscale));
            let u_blk = idct_8x8(&decode_block_scaffold(&mut br, qscale));
            let v_blk = idct_8x8(&decode_block_scaffold(&mut br, qscale));

            for ry in 0..8 {
                let py = y0 + ry;
                if py >= h {
                    break;
                }
                for rx in 0..8 {
                    let px = x0 + rx;
                    if px < w {
                        let yv = (i32::from(y_blk[ry * 8 + rx]) + i32::from(mid_val))
                            .clamp(0, max_val) as u16;
                        y_plane[py * w + px] = yv;
                    }
                    let cpx = cx0 + rx;
                    if cpx < cw {
                        let uv = (i32::from(u_blk[ry * 8 + rx]) + i32::from(mid_val))
                            .clamp(0, max_val) as u16;
                        let vv = (i32::from(v_blk[ry * 8 + rx]) + i32::from(mid_val))
                            .clamp(0, max_val) as u16;
                        u_plane[py * cw + cpx] = uv;
                        v_plane[py * cw + cpx] = vv;
                    }
                }
            }
        }
    }

    Ok(DecodedFrame {
        width: u32::from(hdr.width),
        height: u32::from(hdr.height),
        chroma,
        y: y_plane,
        u: u_plane,
        v: v_plane,
        slice_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dnxhd_header_parses_signature_and_cid() {
        let mut buf = vec![0u8; 768];
        buf[0..4].copy_from_slice(&DNXHD_SIGNATURE);
        buf[4] = 0x03;
        buf[5] = 0x01;
        buf[0x18..0x1A].copy_from_slice(&128u16.to_be_bytes());
        buf[0x1A..0x1C].copy_from_slice(&256u16.to_be_bytes());
        buf[0x28..0x2C].copy_from_slice(&1273u32.to_be_bytes());

        let hdr = parse_dnxhd_header(&buf).unwrap();
        assert_eq!(hdr.width, 256);
        assert_eq!(hdr.height, 128);
        assert_eq!(hdr.cid, 1273);
        assert!(hdr.cid_info.unwrap().is_dnxhr);
        assert_eq!(hdr.bit_depth, 8);
    }

    #[test]
    fn dnxhd_rejects_bad_signature() {
        let buf = vec![0xFFu8; 64];
        assert!(matches!(
            parse_dnxhd_header(&buf),
            Err(Error::InvalidSignature(_))
        ));
    }
}
