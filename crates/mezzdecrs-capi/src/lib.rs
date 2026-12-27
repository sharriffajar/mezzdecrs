//! Quarantined C ABI layer for `mezzdecrs` (target SONAME `libmezzdec.so.0`).
//!
//! All `unsafe` code is isolated here with `catch_unwind` and null/bounds guards.

use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;

use mezzdecrs_core::dnxhd;
use mezzdecrs_core::ffv1;
use mezzdecrs_core::prores;
use mezzdecrs_core::{probe_codec, ChromaFormat, DecodedFrame};

static VERSION_C: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// Status codes returned by C ABI functions.
pub const MEZZDEC_OK: i32 = 0;
pub const MEZZDEC_ERR_NULL: i32 = -1;
pub const MEZZDEC_ERR_INVALID_ARG: i32 = -2;
pub const MEZZDEC_ERR_DECODE: i32 = -3;
pub const MEZZDEC_ERR_CRC: i32 = -4;
pub const MEZZDEC_ERR_PANIC: i32 = -99;

/// Owned decoded planar YUV frame returned across the C ABI.
/// Callers must release memory using `mezzdecrs_free_frame`.
#[repr(C)]
pub struct MezzDecFrame {
    pub y_data: *mut u16,
    pub y_len: usize,
    pub y_cap: usize,
    pub u_data: *mut u16,
    pub u_len: usize,
    pub u_cap: usize,
    pub v_data: *mut u16,
    pub v_len: usize,
    pub v_cap: usize,
    pub width: u32,
    pub height: u32,
    /// 0 = YUV420p8, 1 = YUV422p8, 2 = YUV422p10, 3 = YUV444p8.
    pub chroma_format: u8,
    pub slice_count: u32,
}

impl Default for MezzDecFrame {
    fn default() -> Self {
        Self {
            y_data: std::ptr::null_mut(),
            y_len: 0,
            y_cap: 0,
            u_data: std::ptr::null_mut(),
            u_len: 0,
            u_cap: 0,
            v_data: std::ptr::null_mut(),
            v_len: 0,
            v_cap: 0,
            width: 0,
            height: 0,
            chroma_format: 0,
            slice_count: 0,
        }
    }
}

fn vec_into_raw(mut v: Vec<u16>) -> (*mut u16, usize, usize) {
    let len = v.len();
    let cap = v.capacity();
    let ptr = v.as_mut_ptr();
    std::mem::forget(v);
    (ptr, len, cap)
}

unsafe fn write_frame_out(frame: DecodedFrame, out: *mut MezzDecFrame) -> i32 {
    let chroma_format = match frame.chroma {
        ChromaFormat::Yuv420p8 => 0,
        ChromaFormat::Yuv422p8 => 1,
        ChromaFormat::Yuv422p10 => 2,
        ChromaFormat::Yuv444p8 => 3,
    };
    let (y_data, y_len, y_cap) = vec_into_raw(frame.y);
    let (u_data, u_len, u_cap) = vec_into_raw(frame.u);
    let (v_data, v_len, v_cap) = vec_into_raw(frame.v);
    *out = MezzDecFrame {
        y_data,
        y_len,
        y_cap,
        u_data,
        u_len,
        u_cap,
        v_data,
        v_len,
        v_cap,
        width: frame.width,
        height: frame.height,
        chroma_format,
        slice_count: frame.slice_count as u32,
    };
    MEZZDEC_OK
}

/// Returns the crate version as a null-terminated C string.
#[no_mangle]
pub extern "C" fn mezzdecrs_version() -> *const c_char {
    VERSION_C.as_ptr().cast()
}

/// Frees a `MezzDecFrame` previously allocated by a `mezzdecrs_decode_*` function.
/// Safe to call with null pointers or zero-length planes.
///
/// # Safety
/// `frame` must either be null or point to a `MezzDecFrame` populated by this library.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_free_frame(frame: *mut MezzDecFrame) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if frame.is_null() {
            return;
        }
        let f = &mut *frame;
        if !f.y_data.is_null() && f.y_cap > 0 {
            let _ = Vec::from_raw_parts(f.y_data, f.y_len, f.y_cap);
        }
        if !f.u_data.is_null() && f.u_cap > 0 {
            let _ = Vec::from_raw_parts(f.u_data, f.u_len, f.u_cap);
        }
        if !f.v_data.is_null() && f.v_cap > 0 {
            let _ = Vec::from_raw_parts(f.v_data, f.v_len, f.v_cap);
        }
        *f = MezzDecFrame::default();
    }));
}

/// Probes leading packet bytes and returns: 0 = Unknown, 1 = ProRes, 2 = DNxHD.
///
/// # Safety
/// `data_ptr` must be valid for `data_len` bytes when non-null.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_probe_codec(data_ptr: *const u8, data_len: usize) -> u8 {
    if data_ptr.is_null() {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let data = slice::from_raw_parts(data_ptr, data_len);
        probe_codec(data) as u8
    }))
    .unwrap_or(0)
}

/// Decodes an Apple ProRes 422 `icpf` packet into planar YUV422p10.
///
/// # Safety
/// `data_ptr` must be valid for `data_len` bytes and `out` must be writable.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_decode_prores(
    data_ptr: *const u8,
    data_len: usize,
    out: *mut MezzDecFrame,
) -> i32 {
    if data_ptr.is_null() || out.is_null() {
        return MEZZDEC_ERR_NULL;
    }
    if data_len == 0 {
        return MEZZDEC_ERR_INVALID_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let data = slice::from_raw_parts(data_ptr, data_len);
        match prores::decode_prores_frame(data) {
            Ok(frame) => write_frame_out(frame, out),
            Err(mezzdecrs_core::Error::CrcMismatch { .. }) => MEZZDEC_ERR_CRC,
            Err(_) => MEZZDEC_ERR_DECODE,
        }
    }))
    .unwrap_or(MEZZDEC_ERR_PANIC)
}

/// Decodes an Avid DNxHD/DNxHR packet into planar YUV.
///
/// # Safety
/// `data_ptr` must be valid for `data_len` bytes and `out` must be writable.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_decode_dnxhd(
    data_ptr: *const u8,
    data_len: usize,
    out: *mut MezzDecFrame,
) -> i32 {
    if data_ptr.is_null() || out.is_null() {
        return MEZZDEC_ERR_NULL;
    }
    if data_len == 0 {
        return MEZZDEC_ERR_INVALID_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let data = slice::from_raw_parts(data_ptr, data_len);
        match dnxhd::decode_dnxhd_frame(data) {
            Ok(frame) => write_frame_out(frame, out),
            Err(_) => MEZZDEC_ERR_DECODE,
        }
    }))
    .unwrap_or(MEZZDEC_ERR_PANIC)
}

/// Verifies the trailing CRC-32/IEEE checksum on an FFV1 v3 configuration record.
/// Returns 1 if valid, 0 if invalid or null.
///
/// # Safety
/// `cfg_ptr` must be valid for `cfg_len` bytes when non-null.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_ffv1_verify_config_crc(
    cfg_ptr: *const u8,
    cfg_len: usize,
) -> i32 {
    if cfg_ptr.is_null() {
        return 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let cfg = slice::from_raw_parts(cfg_ptr, cfg_len);
        i32::from(ffv1::verify_config_record_crc(cfg))
    }))
    .unwrap_or(0)
}

/// Decodes an FFV1 v3 intra-frame packet.
///
/// # Safety
/// `cfg_ptr` must be valid for `cfg_len` bytes, `frame_ptr` for `frame_len` bytes,
/// and `out` must be writable.
#[no_mangle]
pub unsafe extern "C" fn mezzdecrs_decode_ffv1(
    cfg_ptr: *const u8,
    cfg_len: usize,
    frame_ptr: *const u8,
    frame_len: usize,
    width: u32,
    height: u32,
    out: *mut MezzDecFrame,
) -> i32 {
    if cfg_ptr.is_null() || frame_ptr.is_null() || out.is_null() {
        return MEZZDEC_ERR_NULL;
    }
    if cfg_len == 0 || frame_len == 0 || width == 0 || height == 0 {
        return MEZZDEC_ERR_INVALID_ARG;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let cfg = slice::from_raw_parts(cfg_ptr, cfg_len);
        let frame_data = slice::from_raw_parts(frame_ptr, frame_len);
        match ffv1::decode_ffv1_frame(cfg, frame_data, width, height) {
            Ok(frame) => write_frame_out(frame, out),
            Err(mezzdecrs_core::Error::CrcMismatch { .. }) => MEZZDEC_ERR_CRC,
            Err(_) => MEZZDEC_ERR_DECODE,
        }
    }))
    .unwrap_or(MEZZDEC_ERR_PANIC)
}
