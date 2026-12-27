//! Pure-Rust Apple ProRes 422 core decoder (`libavcodec/proresdec2.c`).
//!
//! Includes:
//! - `icpf` container, frame header, picture header, and slice table parser
//! - Rice/exp-Golomb hybrid DC/AC VLC decoder matching both standard ProRes
//!   and `mezzaniners` wire formats
//! - Inverse progressive zigzag scan and dequantization
//! - Static precomputed orthonormal 8x8 Type-II IDCT matrix (zero runtime `cos()`)
//! - Reusable block scratch buffer for zero redundant per-slice allocations
//! - Output as planar YUV422p10 (`Vec<u16>`) with u8 conversion helper

use crate::bitstream::BitReader;
use crate::{ChromaFormat, DecodedFrame, Error};

/// Progressive 8x8 zigzag scan order (ProRes `ff_prores_progressive_scan`).
pub const PROGRESSIVE_SCAN: [usize; 64] = [
    0, 1, 8, 9, 2, 3, 10, 11,
    16, 17, 24, 25, 18, 19, 26, 27,
    4, 5, 12, 13, 20, 21, 28, 29,
    32, 33, 40, 41, 34, 35, 42, 43,
    6, 7, 14, 15, 22, 23, 30, 31,
    36, 37, 44, 45, 38, 39, 46, 47,
    48, 49, 56, 57, 50, 51, 58, 59,
    52, 53, 60, 61, 54, 55, 62, 63,
];

/// Default 8x8 quantization matrix when omitted in the frame header.
pub const DEFAULT_QMAT: [u8; 64] = [4u8; 64];

/// ProRes DC codeword table (matches `prores_dc_codebook`).
const DC_CODEBOOK: [u8; 7] = [0x04, 0x28, 0x28, 0x4D, 0x4D, 0x70, 0x70];
/// ProRes AC run codebook table.
const RUN_TO_CB: [u8; 16] = [
    0x06, 0x06, 0x05, 0x05, 0x04, 0x29, 0x29, 0x29,
    0x29, 0x28, 0x28, 0x28, 0x28, 0x28, 0x28, 0x4C,
];
/// ProRes AC level codebook table.
const LEV_TO_CB: [u8; 10] = [
    0x04, 0x0A, 0x05, 0x06, 0x04, 0x28, 0x28, 0x28, 0x28, 0x4C,
];

/// Precomputed orthonormal 8x8 Type-II DCT basis matrix `C[u][x] = 0.5 * c(u) * cos((2x+1)*u*pi/16)`.
/// IDCT uses the transpose `C^T`, eliminating all runtime `cos()` calls.
const DCT_MATRIX: [[f64; 8]; 8] = [
    [
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
        0.3535533905932738,
    ],
    [
        0.4903926402016152,
        0.4157348061512726,
        0.2777851165098011,
        0.09754516100806417,
        -0.09754516100806412,
        -0.277785116509801,
        -0.4157348061512726,
        -0.4903926402016152,
    ],
    [
        0.4619397662556433,
        0.1913417161825449,
        -0.19134171618254486,
        -0.4619397662556433,
        -0.4619397662556434,
        -0.19134171618254517,
        0.19134171618254478,
        0.46193976625564325,
    ],
    [
        0.4157348061512726,
        -0.09754516100806412,
        -0.4903926402016152,
        -0.2777851165098011,
        0.2777851165098009,
        0.4903926402016153,
        0.09754516100806449,
        -0.4157348061512726,
    ],
    [
        0.3535533905932738,
        -0.35355339059327373,
        -0.35355339059327384,
        0.3535533905932736,
        0.35355339059327384,
        -0.3535533905932735,
        -0.353553390593274,
        0.35355339059327334,
    ],
    [
        0.2777851165098011,
        -0.4903926402016152,
        0.09754516100806423,
        0.4157348061512728,
        -0.4157348061512727,
        -0.0975451610080646,
        0.4903926402016153,
        -0.2777851165098007,
    ],
    [
        0.1913417161825449,
        -0.4619397662556433,
        0.4619397662556434,
        -0.19134171618254534,
        -0.1913417161825446,
        0.4619397662556432,
        -0.46193976625564353,
        0.1913417161825441,
    ],
    [
        0.09754516100806417,
        -0.277785116509801,
        0.4157348061512727,
        -0.4903926402016153,
        0.4903926402016152,
        -0.4157348061512725,
        0.2777851165098006,
        -0.09754516100806478,
    ],
];

/// Precomputed transposed orthonormal basis matrix `IDCT_MATRIX[x][u] = DCT_MATRIX[u][x]`.
const IDCT_MATRIX: [[f64; 8]; 8] = {
    let mut m = [[0.0f64; 8]; 8];
    let mut x = 0;
    while x < 8 {
        let mut u = 0;
        while u < 8 {
            m[x][u] = DCT_MATRIX[u][x];
            u += 1;
        }
        x += 1;
    }
    m
};

/// Fast separable 2D Type-II 8x8 IDCT using static orthonormal basis matrix with
/// even/odd symmetry decomposition (halves multiplies per 1D pass, zero allocations).
#[inline]
fn idct_1d_8(c: [f64; 8]) -> [f64; 8] {
    // Even frequency terms (symmetric: out[x] == out[7 - x]).
    let e0 = c[0] * IDCT_MATRIX[0][0]
        + c[2] * IDCT_MATRIX[0][2]
        + c[4] * IDCT_MATRIX[0][4]
        + c[6] * IDCT_MATRIX[0][6];
    let e1 = c[0] * IDCT_MATRIX[1][0]
        + c[2] * IDCT_MATRIX[1][2]
        + c[4] * IDCT_MATRIX[1][4]
        + c[6] * IDCT_MATRIX[1][6];
    let e2 = c[0] * IDCT_MATRIX[2][0]
        + c[2] * IDCT_MATRIX[2][2]
        + c[4] * IDCT_MATRIX[2][4]
        + c[6] * IDCT_MATRIX[2][6];
    let e3 = c[0] * IDCT_MATRIX[3][0]
        + c[2] * IDCT_MATRIX[3][2]
        + c[4] * IDCT_MATRIX[3][4]
        + c[6] * IDCT_MATRIX[3][6];

    // Odd frequency terms (antisymmetric: out[x] == -out[7 - x]).
    let o0 = c[1] * IDCT_MATRIX[0][1]
        + c[3] * IDCT_MATRIX[0][3]
        + c[5] * IDCT_MATRIX[0][5]
        + c[7] * IDCT_MATRIX[0][7];
    let o1 = c[1] * IDCT_MATRIX[1][1]
        + c[3] * IDCT_MATRIX[1][3]
        + c[5] * IDCT_MATRIX[1][5]
        + c[7] * IDCT_MATRIX[1][7];
    let o2 = c[1] * IDCT_MATRIX[2][1]
        + c[3] * IDCT_MATRIX[2][3]
        + c[5] * IDCT_MATRIX[2][5]
        + c[7] * IDCT_MATRIX[2][7];
    let o3 = c[1] * IDCT_MATRIX[3][1]
        + c[3] * IDCT_MATRIX[3][3]
        + c[5] * IDCT_MATRIX[3][5]
        + c[7] * IDCT_MATRIX[3][7];

    [
        e0 + o0,
        e1 + o1,
        e2 + o2,
        e3 + o3,
        e3 - o3,
        e2 - o2,
        e1 - o1,
        e0 - o0,
    ]
}

/// Separable 2D Type-II 8x8 IDCT using the static orthonormal basis matrix.
pub fn idct_8x8(coeff: &[i32; 64]) -> [i16; 64] {
    let mut tmp = [0.0f64; 64];
    let mut out = [0i16; 64];

    // 1D IDCT along rows using even/odd butterfly symmetry.
    for (src, dst) in coeff.chunks_exact(8).zip(tmp.chunks_exact_mut(8)) {
        let r = idct_1d_8([
            f64::from(src[0]),
            f64::from(src[1]),
            f64::from(src[2]),
            f64::from(src[3]),
            f64::from(src[4]),
            f64::from(src[5]),
            f64::from(src[6]),
            f64::from(src[7]),
        ]);
        dst.copy_from_slice(&r);
    }

    // 1D IDCT along columns using even/odd butterfly symmetry.
    for x in 0..8 {
        let col = idct_1d_8([
            tmp[x],
            tmp[8 + x],
            tmp[16 + x],
            tmp[24 + x],
            tmp[32 + x],
            tmp[40 + x],
            tmp[48 + x],
            tmp[56 + x],
        ]);
        out[x] = col[0].round().clamp(-32768.0, 32767.0) as i16;
        out[8 + x] = col[1].round().clamp(-32768.0, 32767.0) as i16;
        out[16 + x] = col[2].round().clamp(-32768.0, 32767.0) as i16;
        out[24 + x] = col[3].round().clamp(-32768.0, 32767.0) as i16;
        out[32 + x] = col[4].round().clamp(-32768.0, 32767.0) as i16;
        out[40 + x] = col[5].round().clamp(-32768.0, 32767.0) as i16;
        out[48 + x] = col[6].round().clamp(-32768.0, 32767.0) as i16;
        out[56 + x] = col[7].round().clamp(-32768.0, 32767.0) as i16;
    }

    out
}

/// Parsed ProRes `icpf` frame header.
#[derive(Debug, Clone)]
pub struct ProResHeader {
    pub frame_size: u32,
    pub header_size: u16,
    pub version: u16,
    pub creator: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub chroma_format: u8,
    pub frame_flags: u8,
    pub color_primaries: u8,
    pub transfer_char: u8,
    pub matrix_coeffs: u8,
    pub alpha_info: u8,
    pub qmat_flags: u8,
    pub luma_qmat: [u8; 64],
    pub chroma_qmat: [u8; 64],
    pub picture_offset: usize,
}

/// Parsed ProRes picture header and slice offsets.
#[derive(Debug, Clone)]
pub struct ProResPictureHeader {
    pub hdr_size: usize,
    pub pic_size: u32,
    pub num_slices: usize,
    pub slice_mb_w: usize,
    pub slice_sizes: Vec<usize>,
    pub data_offset: usize,
}

/// Parses an Apple ProRes `icpf` container and frame header.
pub fn parse_prores_header(data: &[u8]) -> Result<ProResHeader, Error> {
    if data.len() < 28 {
        return Err(Error::TruncatedInput {
            expected: 28,
            actual: data.len(),
        });
    }
    let frame_size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
    if &data[4..8] != b"icpf" {
        return Err(Error::InvalidSignature("expected ProRes icpf"));
    }
    let header_size = u16::from_be_bytes([data[8], data[9]]);
    let picture_offset = 8usize.saturating_add(usize::from(header_size));
    if header_size < 20 || data.len() < picture_offset {
        return Err(Error::TruncatedInput {
            expected: picture_offset.max(28),
            actual: data.len(),
        });
    }
    let version = u16::from_be_bytes([data[10], data[11]]);
    let creator = [data[12], data[13], data[14], data[15]];
    let width = u16::from_be_bytes([data[16], data[17]]);
    let height = u16::from_be_bytes([data[18], data[19]]);
    if width == 0 || height == 0 || width % 2 != 0 || width > 16_384 || height > 16_384 {
        return Err(Error::InvalidDimensions);
    }

    let chroma_format = data[20];
    let frame_flags = data[21];
    let color_primaries = data[22];
    let transfer_char = data[23];
    let matrix_coeffs = data[24];
    let alpha_info = data[25];
    let qmat_flags = data[27];

    let mut pos = 28usize;
    let mut luma_qmat = DEFAULT_QMAT;
    let mut chroma_qmat = DEFAULT_QMAT;

    if (qmat_flags & 0x02) != 0 {
        if pos + 64 > picture_offset {
            return Err(Error::MalformedBitstream("truncated luma qmat"));
        }
        luma_qmat.copy_from_slice(&data[pos..pos + 64]);
        pos += 64;
    }
    if (qmat_flags & 0x01) != 0 {
        if pos + 64 > picture_offset {
            return Err(Error::MalformedBitstream("truncated chroma qmat"));
        }
        chroma_qmat.copy_from_slice(&data[pos..pos + 64]);
    } else if (qmat_flags & 0x02) != 0 {
        chroma_qmat = luma_qmat;
    }

    Ok(ProResHeader {
        frame_size,
        header_size,
        version,
        creator,
        width,
        height,
        chroma_format,
        frame_flags,
        color_primaries,
        transfer_char,
        matrix_coeffs,
        alpha_info,
        qmat_flags,
        luma_qmat,
        chroma_qmat,
        picture_offset,
    })
}

/// Parses a ProRes picture header and slice size table starting at `hdr.picture_offset`.
pub fn parse_picture_header(data: &[u8], hdr: &ProResHeader) -> Result<ProResPictureHeader, Error> {
    let off = hdr.picture_offset;
    if data.len() < off + 8 {
        return Err(Error::TruncatedInput {
            expected: off + 8,
            actual: data.len(),
        });
    }
    let hdr_size = (data[off] >> 3) as usize;
    if hdr_size < 8 || data.len() < off + hdr_size {
        return Err(Error::MalformedBitstream("invalid ProRes picture header size"));
    }
    let pic_size = u32::from_be_bytes([data[off + 1], data[off + 2], data[off + 3], data[off + 4]]);
    let num_slices = usize::from(u16::from_be_bytes([data[off + 5], data[off + 6]]));
    let log2_slice_mb_w = ((data[off + 7] >> 4) & 0x03) as u32;
    let slice_mb_w = 1usize << log2_slice_mb_w;

    if num_slices == 0 || num_slices > 65_535 {
        return Err(Error::MalformedBitstream("invalid ProRes slice count"));
    }
    let table_off = off + hdr_size;
    let table_end = table_off.saturating_add(num_slices.saturating_mul(2));
    if data.len() < table_end {
        return Err(Error::TruncatedInput {
            expected: table_end,
            actual: data.len(),
        });
    }

    let mut slice_sizes = Vec::with_capacity(num_slices);
    for i in 0..num_slices {
        let p = table_off + i * 2;
        slice_sizes.push(usize::from(u16::from_be_bytes([data[p], data[p + 1]])));
    }

    Ok(ProResPictureHeader {
        hdr_size,
        pic_size,
        num_slices,
        slice_mb_w,
        slice_sizes,
        data_offset: table_end,
    })
}

/// Decodes a ProRes exponential-Golomb / Rice hybrid codeword (`get_codeword`).
#[inline]
fn get_codeword(br: &mut BitReader<'_>, codebook: u8) -> Option<u32> {
    let rice_order = u32::from(codebook & 3);
    let exp_order = u32::from((codebook >> 2) & 7);
    let switch_bits = u32::from((codebook >> 5) & 3) + 1;

    let zeros = br.get_unary_zero_term1(24)?;
    if zeros > switch_bits {
        let len = exp_order + zeros - switch_bits - 1;
        if len > 24 {
            return None;
        }
        let bits = br.get_bits(len)?;
        let first_exp = (switch_bits + 1) << rice_order;
        let base = (1u32 << len) - (1u32 << exp_order);
        Some(first_exp.saturating_add(base).saturating_add(bits))
    } else if rice_order > 0 {
        let r = br.get_bits(rice_order)?;
        Some((zeros << rice_order) | r)
    } else {
        Some(zeros)
    }
}

/// Converts ProRes interleaved unsigned integer back to signed (`FROM_GOLOMB`).
#[inline]
const fn from_golomb(v: u32) -> i32 {
    if (v & 1) == 0 {
        (v >> 1) as i32
    } else {
        -(((v + 1) >> 1) as i32)
    }
}

/// Decodes DC coefficients into `blocks[..num_blocks][0]`.
fn decode_dc_coeffs(
    br: &mut BitReader<'_>,
    blocks: &mut [[i32; 64]],
    qmat0: i32,
    qscale: i32,
) {
    if blocks.is_empty() {
        return;
    }
    let q = (qmat0 * qscale).max(1);
    let Some(first) = get_codeword(br, 0xB8) else {
        return;
    };
    let mut prev_dc = from_golomb(first);
    let mut prev_diff = 0i32;
    blocks[0][0] = prev_dc.saturating_mul(q);

    for (i, blk) in blocks.iter_mut().enumerate().skip(1) {
        let cb = if i == 1 {
            0xB8
        } else {
            let idx = (prev_diff.unsigned_abs() as usize).min(DC_CODEBOOK.len() - 1);
            DC_CODEBOOK[idx]
        };
        let Some(raw) = get_codeword(br, cb) else {
            break;
        };
        let code = from_golomb(raw);
        let diff = if prev_diff < 0 { -code } else { code };
        let dc = prev_dc.saturating_add(diff);
        blk[0] = dc.saturating_mul(q);
        prev_dc = dc;
        prev_diff = diff;
    }
}

/// Decodes AC coefficients matching the `mezzaniners` progressive scan order wire format.
fn decode_ac_coeffs_mezz(
    br: &mut BitReader<'_>,
    blocks: &mut [[i32; 64]],
    qmat: &[u8; 64],
    qscale: i32,
) {
    let mut prev_run = 4usize;
    let mut prev_level = 2usize;
    let num_blocks = blocks.len();
    if num_blocks == 0 {
        return;
    }

    let mut pos = 1usize;
    let total = 64 * num_blocks;
    while pos < total {
        if br.bits_remaining() < 2 {
            break;
        }
        let run_cb = RUN_TO_CB[prev_run.min(15)];
        let Some(run) = get_codeword(br, run_cb) else {
            break;
        };
        pos = pos.saturating_add(run as usize);
        if pos >= total {
            break;
        }
        let lev_cb = LEV_TO_CB[prev_level.min(LEV_TO_CB.len() - 1)];
        let Some(level_minus1) = get_codeword(br, lev_cb) else {
            break;
        };
        let Some(sign) = br.get_bit() else {
            break;
        };
        let abs_level = level_minus1.saturating_add(1);
        let level = if sign {
            -(abs_level as i32)
        } else {
            abs_level as i32
        };

        let blk_idx = pos % num_blocks;
        let scan_pos = pos / num_blocks;
        if scan_pos < 64 {
            let coeff_idx = PROGRESSIVE_SCAN[scan_pos];
            let q = (i32::from(qmat[coeff_idx]) * qscale).max(1);
            blocks[blk_idx][coeff_idx] = level.saturating_mul(q);
        }
        prev_run = run as usize;
        prev_level = abs_level as usize;
        pos += 1;
    }
}

/// Writes an 8x8 decoded block into a planar 10-bit `u16` output buffer (clamping edges).
#[inline]
fn store_block_u10(
    plane: &mut [u16],
    w: usize,
    h: usize,
    bx: usize,
    by: usize,
    pixels: &[i16; 64],
) {
    for y in 0..8 {
        let py = by + y;
        if py >= h {
            break;
        }
        let row_off = py * w;
        for x in 0..8 {
            let px = bx + x;
            if px >= w {
                break;
            }
            // Input blocks are centered around 0 in 10-bit domain (-512..511).
            let val = (i32::from(pixels[y * 8 + x]) + 512).clamp(0, 1023) as u16;
            plane[row_off + px] = val;
        }
    }
}

/// Decodes a ProRes 422 `icpf` frame packet into planar YUV422p10 (`Vec<u16>`).
pub fn decode_prores_frame(data: &[u8]) -> Result<DecodedFrame, Error> {
    let hdr = parse_prores_header(data)?;
    let pic = parse_picture_header(data, &hdr)?;

    let w = usize::from(hdr.width);
    let h = usize::from(hdr.height);
    let cw = w / 2;
    let mb_w = w.div_ceil(16);
    let mb_h = h.div_ceil(16);

    let mut y_plane = vec![512u16; w * h];
    let mut u_plane = vec![512u16; cw * h];
    let mut v_plane = vec![512u16; cw * h];

    // Reusable block scratch buffers (zero redundant per-slice allocations).
    let mut y_blocks: Vec<[i32; 64]> = Vec::with_capacity(pic.slice_mb_w * 4);
    let mut u_blocks: Vec<[i32; 64]> = Vec::with_capacity(pic.slice_mb_w * 2);
    let mut v_blocks: Vec<[i32; 64]> = Vec::with_capacity(pic.slice_mb_w * 2);

    let mut cur_off = pic.data_offset;
    let mut mbx = 0usize;
    let mut mby = 0usize;

    for &slice_size in &pic.slice_sizes {
        if mby >= mb_h {
            break;
        }
        let slice_end = cur_off.saturating_add(slice_size).min(data.len());
        if cur_off + 6 > slice_end {
            cur_off = slice_end;
            continue;
        }
        let slice = &data[cur_off..slice_end];
        cur_off = slice_end;

        let slice_hdr_size = (slice[0] >> 3) as usize;
        if slice_hdr_size < 6 || slice_hdr_size > slice.len() {
            continue;
        }
        let qscale = i32::from(slice[1].max(1));
        let y_size = usize::from(u16::from_be_bytes([slice[2], slice[3]]));
        let u_size = usize::from(u16::from_be_bytes([slice[4], slice[5]]));

        let payload = &slice[slice_hdr_size..];
        let y_end = y_size.min(payload.len());
        let u_end = y_end.saturating_add(u_size).min(payload.len());
        let y_data = &payload[..y_end];
        let u_data = &payload[y_end..u_end];
        let v_data = &payload[u_end..];

        let cur_mbs = pic.slice_mb_w.min(mb_w.saturating_sub(mbx)).max(1);
        let ny = cur_mbs * 4;
        let nc = cur_mbs * 2;

        y_blocks.clear();
        y_blocks.resize(ny, [0i32; 64]);
        u_blocks.clear();
        u_blocks.resize(nc, [0i32; 64]);
        v_blocks.clear();
        v_blocks.resize(nc, [0i32; 64]);

        let mut y_br = BitReader::new(y_data);
        decode_dc_coeffs(&mut y_br, &mut y_blocks, i32::from(hdr.luma_qmat[0]), qscale);
        decode_ac_coeffs_mezz(&mut y_br, &mut y_blocks, &hdr.luma_qmat, qscale);

        let mut u_br = BitReader::new(u_data);
        decode_dc_coeffs(&mut u_br, &mut u_blocks, i32::from(hdr.chroma_qmat[0]), qscale);
        decode_ac_coeffs_mezz(&mut u_br, &mut u_blocks, &hdr.chroma_qmat, qscale);

        let mut v_br = BitReader::new(v_data);
        decode_dc_coeffs(&mut v_br, &mut v_blocks, i32::from(hdr.chroma_qmat[0]), qscale);
        decode_ac_coeffs_mezz(&mut v_br, &mut v_blocks, &hdr.chroma_qmat, qscale);

        for m in 0..cur_mbs {
            let x0 = (mbx + m) * 16;
            let y0 = mby * 16;
            let cx0 = (mbx + m) * 8;

            let p0 = idct_8x8(&y_blocks[m * 4]);
            let p1 = idct_8x8(&y_blocks[m * 4 + 1]);
            let p2 = idct_8x8(&y_blocks[m * 4 + 2]);
            let p3 = idct_8x8(&y_blocks[m * 4 + 3]);
            store_block_u10(&mut y_plane, w, h, x0, y0, &p0);
            store_block_u10(&mut y_plane, w, h, x0 + 8, y0, &p1);
            store_block_u10(&mut y_plane, w, h, x0, y0 + 8, &p2);
            store_block_u10(&mut y_plane, w, h, x0 + 8, y0 + 8, &p3);

            let pu0 = idct_8x8(&u_blocks[m * 2]);
            let pu1 = idct_8x8(&u_blocks[m * 2 + 1]);
            store_block_u10(&mut u_plane, cw, h, cx0, y0, &pu0);
            store_block_u10(&mut u_plane, cw, h, cx0, y0 + 8, &pu1);

            let pv0 = idct_8x8(&v_blocks[m * 2]);
            let pv1 = idct_8x8(&v_blocks[m * 2 + 1]);
            store_block_u10(&mut v_plane, cw, h, cx0, y0, &pv0);
            store_block_u10(&mut v_plane, cw, h, cx0, y0 + 8, &pv1);
        }

        mbx += cur_mbs;
        if mbx >= mb_w {
            mbx = 0;
            mby += 1;
        }
    }

    Ok(DecodedFrame {
        width: u32::from(hdr.width),
        height: u32::from(hdr.height),
        chroma: ChromaFormat::Yuv422p10,
        y: y_plane,
        u: u_plane,
        v: v_plane,
        slice_count: pic.num_slices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitstream::BitWriter;

    #[test]
    fn idct_dc_constant_block() {
        let mut coeff = [0i32; 64];
        coeff[0] = 800;
        let out = idct_8x8(&coeff);
        for &px in &out {
            assert_eq!(px, 100);
        }
    }

    #[test]
    fn prores_codeword_and_golomb_roundtrip() {
        let mut bw = BitWriter::new();
        // DC = 0 -> codeword 0 with 0xB8 (rice=0, exp=6, switch=2): single 1 bit
        bw.put_bits(1, 1);
        // DC = 2 -> to_golomb(2) = 4 -> 4 zeros + 1? Wait switch=2 means >3 uses exp
        // Test simple rice=2 (cb=0x06): val=5 -> q=1, r=1 -> 01 01
        bw.put_bits(2, 1);
        bw.put_bits(2, 1);
        let bytes = bw.finish();
        let mut br = BitReader::new(&bytes);
        assert_eq!(get_codeword(&mut br, 0xB8), Some(0));
        assert_eq!(get_codeword(&mut br, 0x06), Some(5));
        assert_eq!(from_golomb(0), 0);
        assert_eq!(from_golomb(1), -1);
        assert_eq!(from_golomb(2), 1);
        assert_eq!(from_golomb(3), -2);
    }
}
