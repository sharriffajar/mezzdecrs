//! Pure-Rust FFV1 v3 core decoder (`libavcodec/ffv1dec.c`).
//!
//! Matches `mezzaniners::ffv1` wire format bit-for-bit:
//! - Configuration record parser with CRC-32/IEEE validator
//! - Binary `RangeDecoder` with FFV1 RFC 9043 default state transition table
//! - Golomb-Rice signed symbol decoder
//! - Median predictor inverse (`ffv1_median_pred`)
//! - Multi-slice footer parser with per-slice CRC-32 check

use crate::bitstream::{ffv1_crc32, BitReader};
use crate::{ChromaFormat, DecodedFrame, Error};

/// FFV1 coder type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Ffv1Coder {
    /// Golomb-Rice VLC coder (coder_type = 0).
    GolombRice = 0,
    /// Binary range coder with default state transitions (coder_type = 1).
    RangeDefault = 1,
}

/// Parsed FFV1 v3 configuration record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ffv1ConfigRecord {
    pub version: u32,
    pub micro_version: u32,
    pub coder: Ffv1Coder,
    pub colorspace_type: u32,
    pub bits_per_raw_sample: u32,
    pub chroma_planes: bool,
    pub log2_h_chroma_subsample: u8,
    pub log2_v_chroma_subsample: u8,
    pub extra_plane: bool,
    pub num_h_slices: u32,
    pub num_v_slices: u32,
    pub quant_table_count: u32,
    pub crc_enabled: bool,
    pub intra: bool,
    pub crc_valid: bool,
}

/// Default FFV1 state transition table (RFC 9043 Section 4.1.2).
pub const DEFAULT_STATE_TRANSITION: [u8; 256] = [
    0, 0, 0, 0, 0, 0, 0, 0, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43,
    44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59,
    60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75,
    76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91,
    92, 93, 94, 95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107,
    108, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 120, 121, 122, 123,
    124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135, 136, 137, 138, 139,
    140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154, 155,
    156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171,
    172, 173, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186, 187,
    188, 189, 190, 191, 192, 193, 194, 195, 196, 197, 198, 199, 200, 201, 202, 203,
    204, 205, 206, 207, 208, 209, 210, 211, 212, 213, 214, 215, 216, 217, 218, 219,
    220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 235,
    236, 237, 238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251,
    252, 253, 254, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
];

/// Binary Range Decoder matching FFV1 RFC 9043 and `mezzaniners::ffv1::RangeCoder`.
#[derive(Debug, Clone)]
pub struct RangeDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    low: i32,
    range: i32,
    zero_state: [u8; 256],
    one_state: [u8; 256],
}

impl<'a> RangeDecoder<'a> {
    /// Creates a new `RangeDecoder` over `data` with FFV1 default state transitions.
    pub fn new(data: &'a [u8]) -> Self {
        let mut zero_state = [0u8; 256];
        let mut one_state = [0u8; 256];
        for i in 1..255 {
            one_state[i] = DEFAULT_STATE_TRANSITION[i].clamp(1, 255);
            zero_state[256 - i] = 0u8.wrapping_sub(one_state[i]).clamp(1, 255);
        }
        zero_state[1] = 1;
        one_state[255] = 255;

        let b0 = data.first().copied().unwrap_or(0);
        let b1 = data.get(1).copied().unwrap_or(0);
        let low = (i32::from(b0) << 8) | i32::from(b1);
        let pos = data.len().min(2);

        Self {
            data,
            pos,
            low,
            range: 0xFF00,
            zero_state,
            one_state,
        }
    }

    #[inline]
    fn refill(&mut self) {
        if self.range < 0x100 {
            self.range <<= 8;
            let next_byte = if self.pos < self.data.len() {
                let b = self.data[self.pos];
                self.pos += 1;
                b
            } else {
                0
            };
            self.low = (self.low << 8) | i32::from(next_byte);
        }
    }

    /// Decodes a single binary decision using adaptive probability `state`.
    #[inline]
    pub fn get_rac(&mut self, state: &mut u8) -> bool {
        let s = (*state as usize).clamp(1, 255);
        let range1 = ((self.range * s as i32) >> 8).clamp(1, self.range - 1);
        self.range -= range1;
        let bit = if self.low < self.range {
            *state = self.zero_state[s];
            false
        } else {
            self.low -= self.range;
            self.range = range1;
            *state = self.one_state[s];
            true
        };
        self.refill();
        bit
    }

    /// Decodes a signed or unsigned symbol matching `mezzaniners::ffv1::RangeCoder::put_symbol`.
    pub fn get_symbol(&mut self, state: &mut [u8; 32], is_signed: bool) -> i32 {
        if self.get_rac(&mut state[0]) {
            return 0;
        }
        let mut e = 0usize;
        while e < 10 && self.get_rac(&mut state[1 + e]) {
            e += 1;
        }
        if e == 10 {
            let term = (1 + e).min(state.len() - 1);
            let _ = self.get_rac(&mut state[term]);
        }
        let mut a = 1u32 << e;
        for i in (0..e).rev() {
            let idx = (22 + i).min(state.len() - 1);
            if self.get_rac(&mut state[idx]) {
                a |= 1u32 << i;
            }
        }
        if is_signed {
            let sign_idx = (11 + e.min(10)).min(state.len() - 1);
            if self.get_rac(&mut state[sign_idx]) {
                return -(a as i32);
            }
        }
        a as i32
    }

    /// Returns the number of bytes read from the input buffer so far.
    #[inline]
    pub fn bytes_consumed(&self) -> usize {
        self.pos
    }
}

/// FFV1 median predictor: `median(left, top, left + top - top_left)`.
#[inline]
pub fn ffv1_median_pred(left: i32, top: i32, top_left: i32) -> i32 {
    let grad = left + top - top_left;
    let lo = left.min(top);
    let hi = left.max(top);
    grad.clamp(lo, hi)
}

/// Decodes a signed residual coded with `mezzaniners::ffv1::put_golomb_rice`.
#[inline]
pub fn get_golomb_rice(br: &mut BitReader<'_>, k: u32) -> Option<i32> {
    let mut q = 0u32;
    while q < 16 {
        let bit = br.get_bit()?;
        if bit {
            break;
        }
        q += 1;
    }
    let u = if q < 16 {
        let r = if k > 0 { br.get_bits(k)? } else { 0 };
        (q << k) | r
    } else {
        br.get_bits(8)?
    };
    let v = if (u & 1) == 0 {
        (u >> 1) as i32
    } else {
        -(((u + 1) >> 1) as i32)
    };
    Some(v)
}

/// Verifies the trailing FFV1 CRC-32 checksum on a configuration record.
pub fn verify_config_record_crc(record: &[u8]) -> bool {
    if record.len() < 5 {
        return false;
    }
    let body = &record[..record.len() - 4];
    let stored = u32::from_be_bytes([
        record[record.len() - 4],
        record[record.len() - 3],
        record[record.len() - 2],
        record[record.len() - 1],
    ]);
    ffv1_crc32(body) == stored
}

/// Parses and validates an FFV1 v3 configuration record.
pub fn parse_config_record(record: &[u8]) -> Result<Ffv1ConfigRecord, Error> {
    if record.len() < 5 {
        return Err(Error::TruncatedInput {
            expected: 5,
            actual: record.len(),
        });
    }
    let crc_valid = verify_config_record_crc(record);
    if !crc_valid {
        return Err(Error::CrcMismatch {
            expected: u32::from_be_bytes([
                record[record.len() - 4],
                record[record.len() - 3],
                record[record.len() - 2],
                record[record.len() - 1],
            ]),
            actual: ffv1_crc32(&record[..record.len() - 4]),
        });
    }

    let body = &record[..record.len() - 4];
    let mut rd = RangeDecoder::new(body);
    let mut st = [128u8; 32];

    let version = rd.get_symbol(&mut st, false).max(0) as u32;
    let micro_version = rd.get_symbol(&mut st, false).max(0) as u32;
    let coder_raw = rd.get_symbol(&mut st, false);
    let coder = match coder_raw {
        0 => Ffv1Coder::GolombRice,
        1 => Ffv1Coder::RangeDefault,
        _ => return Err(Error::MalformedBitstream("unsupported FFV1 coder_type")),
    };
    let colorspace_type = rd.get_symbol(&mut st, false).max(0) as u32;
    let bits_per_raw_sample = rd.get_symbol(&mut st, false).max(0) as u32;
    let chroma_planes = rd.get_symbol(&mut st, false) != 0;
    let log2_h = rd.get_symbol(&mut st, false).clamp(0, 4) as u8;
    let log2_v = rd.get_symbol(&mut st, false).clamp(0, 4) as u8;
    let extra_plane = rd.get_symbol(&mut st, false) != 0;
    let num_h_slices = (rd.get_symbol(&mut st, false).max(0) as u32) + 1;
    let num_v_slices = (rd.get_symbol(&mut st, false).max(0) as u32) + 1;
    let quant_table_count = rd.get_symbol(&mut st, false).max(0) as u32;
    let crc_enabled = rd.get_symbol(&mut st, false) != 0;
    let intra = rd.get_symbol(&mut st, false) != 0;

    Ok(Ffv1ConfigRecord {
        version,
        micro_version,
        coder,
        colorspace_type,
        bits_per_raw_sample,
        chroma_planes,
        log2_h_chroma_subsample: log2_h,
        log2_v_chroma_subsample: log2_v,
        extra_plane,
        num_h_slices,
        num_v_slices,
        quant_table_count,
        crc_enabled,
        intra,
        crc_valid,
    })
}

/// Decodes a single rectangular slice plane with median predictor inverse.
/// Uses slice-indexed row windows to eliminate inner-loop bounds checks.
#[allow(clippy::too_many_arguments)]
fn decode_slice_plane(
    plane: &mut [u16],
    stride: usize,
    x0: usize,
    y0: usize,
    sw: usize,
    sh: usize,
    coder: Ffv1Coder,
    rd: &mut RangeDecoder<'_>,
    br: &mut BitReader<'_>,
) {
    if sw == 0 || sh == 0 {
        return;
    }
    let mut state = [128u8; 32];

    // First row: predict from left.
    let mut prev_cur = 0i32;
    let row0_off = y0 * stride + x0;
    let row0 = &mut plane[row0_off..row0_off + sw];
    match coder {
        Ffv1Coder::RangeDefault => {
            for px in row0.iter_mut() {
                let diff = rd.get_symbol(&mut state, true);
                let cur = (prev_cur + diff).rem_euclid(256);
                *px = cur as u16;
                prev_cur = cur;
            }
        }
        Ffv1Coder::GolombRice => {
            for px in row0.iter_mut() {
                let diff = get_golomb_rice(br, 2).unwrap_or(0);
                let cur = (prev_cur + diff).rem_euclid(256);
                *px = cur as u16;
                prev_cur = cur;
            }
        }
    }

    // Interior rows: median predictor inverse using split_at_mut for bounds-free row access.
    for ly in 1..sh {
        let y = y0 + ly;
        let prev_off = (y - 1) * stride + x0;
        let cur_off = y * stride + x0;
        let (head, tail) = plane.split_at_mut(cur_off);
        let prev_row = &head[prev_off..prev_off + sw];
        let cur_row = &mut tail[..sw];

        let mut tl = i32::from(prev_row[0]);
        let diff0 = match coder {
            Ffv1Coder::RangeDefault => rd.get_symbol(&mut state, true),
            Ffv1Coder::GolombRice => get_golomb_rice(br, 2).unwrap_or(0),
        };
        let mut left = (tl + diff0).rem_euclid(256);
        cur_row[0] = left as u16;

        match coder {
            Ffv1Coder::RangeDefault => {
                for (dst, &top_u16) in cur_row[1..].iter_mut().zip(&prev_row[1..]) {
                    let top = i32::from(top_u16);
                    let pred = ffv1_median_pred(left, top, tl);
                    let diff = rd.get_symbol(&mut state, true);
                    let cur = (pred + diff).rem_euclid(256);
                    *dst = cur as u16;
                    left = cur;
                    tl = top;
                }
            }
            Ffv1Coder::GolombRice => {
                for (dst, &top_u16) in cur_row[1..].iter_mut().zip(&prev_row[1..]) {
                    let top = i32::from(top_u16);
                    let pred = ffv1_median_pred(left, top, tl);
                    let diff = get_golomb_rice(br, 2).unwrap_or(0);
                    let cur = (pred + diff).rem_euclid(256);
                    *dst = cur as u16;
                    left = cur;
                    tl = top;
                }
            }
        }
    }
}

/// Decodes an FFV1 v3 intra-frame packet produced by `mezzaniners::ffv1`.
pub fn decode_ffv1_frame(
    config_record: &[u8],
    frame_data: &[u8],
    width: u32,
    height: u32,
) -> Result<DecodedFrame, Error> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Err(Error::InvalidDimensions);
    }
    let cfg = parse_config_record(config_record)?;
    let lh = cfg.log2_h_chroma_subsample;
    let lv = cfg.log2_v_chroma_subsample;
    let cw = w.div_ceil(1 << lh);
    let ch = h.div_ceil(1 << lv);
    let chroma = match (lh, lv) {
        (1, 1) => ChromaFormat::Yuv420p8,
        (1, 0) => ChromaFormat::Yuv422p8,
        _ => ChromaFormat::Yuv444p8,
    };

    let footer_len = if cfg.crc_enabled { 8usize } else { 4usize };
    let nh = (cfg.num_h_slices as usize).max(1).min(w);
    let nv = (cfg.num_v_slices as usize).max(1).min(h);

    // Walk slice footers backward from the end of frame_data.
    let mut slice_ranges: Vec<(usize, usize)> = Vec::with_capacity(nh * nv);
    let mut end = frame_data.len();
    while end >= footer_len {
        let footer_start = end - footer_len;
        let slice_size = (usize::from(frame_data[footer_start]) << 16)
            | (usize::from(frame_data[footer_start + 1]) << 8)
            | usize::from(frame_data[footer_start + 2]);
        let start = footer_start.checked_sub(slice_size).ok_or(Error::MalformedBitstream(
            "FFV1 slice size exceeds remaining packet bytes",
        ))?;

        if cfg.crc_enabled {
            let stored_crc = u32::from_be_bytes([
                frame_data[end - 4],
                frame_data[end - 3],
                frame_data[end - 2],
                frame_data[end - 1],
            ]);
            let actual_crc = ffv1_crc32(&frame_data[start..end - 4]);
            if actual_crc != stored_crc {
                return Err(Error::CrcMismatch {
                    expected: stored_crc,
                    actual: actual_crc,
                });
            }
        }

        slice_ranges.push((start, footer_start));
        end = start;
    }
    if end != 0 {
        return Err(Error::MalformedBitstream("trailing bytes before first FFV1 slice"));
    }
    slice_ranges.reverse();

    let mut y_plane = vec![0u16; w * h];
    let mut u_plane = vec![128u16; cw * ch];
    let mut v_plane = vec![128u16; cw * ch];

    for (start, footer_start) in &slice_ranges {
        let slice_bytes = &frame_data[*start..*footer_start];
        let mut rd = RangeDecoder::new(slice_bytes);
        let mut hdr_st = [128u8; 32];
        let sx = rd.get_symbol(&mut hdr_st, false).max(0) as usize;
        let sy = rd.get_symbol(&mut hdr_st, false).max(0) as usize;
        let _sw = rd.get_symbol(&mut hdr_st, false);
        let _sh = rd.get_symbol(&mut hdr_st, false);

        if sx >= nh || sy >= nv {
            continue;
        }
        let x0 = (w * sx) / nh;
        let x1 = (w * (sx + 1)) / nh;
        let y0 = (h * sy) / nv;
        let y1 = (h * (sy + 1)) / nv;
        let cx0 = x0 >> lh;
        let cx1 = x1.div_ceil(1 << lh).min(cw);
        let cy0 = y0 >> lv;
        let cy1 = y1.div_ceil(1 << lv).min(ch);

        let mut br = match cfg.coder {
            Ffv1Coder::RangeDefault => BitReader::new(&[]),
            Ffv1Coder::GolombRice => {
                // In mezzaniners Golomb-Rice mode, the bit stream is appended after rc.finish().
                let skip = rd.bytes_consumed().min(slice_bytes.len());
                BitReader::new(&slice_bytes[skip..])
            }
        };

        decode_slice_plane(
            &mut y_plane,
            w,
            x0,
            y0,
            x1 - x0,
            y1 - y0,
            cfg.coder,
            &mut rd,
            &mut br,
        );
        decode_slice_plane(
            &mut u_plane,
            cw,
            cx0,
            cy0,
            cx1 - cx0,
            cy1 - cy0,
            cfg.coder,
            &mut rd,
            &mut br,
        );
        decode_slice_plane(
            &mut v_plane,
            cw,
            cx0,
            cy0,
            cx1 - cx0,
            cy1 - cy0,
            cfg.coder,
            &mut rd,
            &mut br,
        );
    }

    Ok(DecodedFrame {
        width,
        height,
        chroma,
        y: y_plane,
        u: u_plane,
        v: v_plane,
        slice_count: slice_ranges.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_predictor_matches_spec() {
        assert_eq!(ffv1_median_pred(10, 20, 15), 15);
        assert_eq!(ffv1_median_pred(10, 20, 0), 20);
        assert_eq!(ffv1_median_pred(10, 20, 30), 10);
    }

    #[test]
    fn config_record_rejects_corrupted_crc() {
        let mut bad = vec![0u8; 16];
        bad[15] ^= 0xFF;
        assert!(!verify_config_record_crc(&bad));
        assert!(matches!(
            parse_config_record(&bad),
            Err(Error::CrcMismatch { .. })
        ));
    }
}
