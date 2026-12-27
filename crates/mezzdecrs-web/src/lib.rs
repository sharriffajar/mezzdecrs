//! Zero-dependency WASM bindings for `mezzdecrs` (`wasm32-unknown-unknown`).
//!
//! Provides a browser-ready mezzanine frame inspector and decoder for
//! Apple ProRes 422 (`icpf`), Avid DNxHD/DNxHR (`0x00000280`), and FFV1 v3.

#![allow(clippy::missing_safety_doc)]

use std::slice;

use mezzdecrs_core::bitstream::crc32_ieee;
use mezzdecrs_core::dnxhd;
use mezzdecrs_core::ffv1;
use mezzdecrs_core::probe_codec;
use mezzdecrs_core::prores;

static mut LAST_RGBA: Vec<u8> = Vec::new();
static mut LAST_WIDTH: u32 = 0;
static mut LAST_HEIGHT: u32 = 0;
static mut LAST_SLICES: u32 = 0;
static mut LAST_CODEC: u32 = 0;
static mut LAST_CRC: u32 = 0;

#[no_mangle]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let mut buf = vec![0u8; len].into_boxed_slice();
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

#[no_mangle]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let slice_ptr = std::ptr::slice_from_raw_parts_mut(ptr, len);
    let _ = Box::from_raw(slice_ptr);
}

#[no_mangle]
pub unsafe extern "C" fn wasm_probe_codec(ptr: *const u8, len: usize) -> u32 {
    if ptr.is_null() || len == 0 {
        return 0;
    }
    let data = slice::from_raw_parts(ptr, len);
    probe_codec(data) as u32
}

/// Decodes a ProRes (`icpf`) or DNxHD/DNxHR (`0x00000280`) packet into RGBA pixels
/// stored inside WASM linear memory. Returns 1 on success, 0 on error.
#[no_mangle]
pub unsafe extern "C" fn wasm_decode_packet(ptr: *const u8, len: usize) -> u32 {
    if ptr.is_null() || len == 0 {
        return 0;
    }
    let data = slice::from_raw_parts(ptr, len);
    let detected = probe_codec(data);
    let frame = match detected {
        mezzdecrs_core::DetectedCodec::ProRes => match prores::decode_prores_frame(data) {
            Ok(f) => f,
            Err(_) => return 0,
        },
        mezzdecrs_core::DetectedCodec::Dnxhd => match dnxhd::decode_dnxhd_frame(data) {
            Ok(f) => f,
            Err(_) => return 0,
        },
        _ => return 0,
    };

    let rgb = frame.to_rgb24();
    let mut rgba = Vec::with_capacity((frame.width as usize) * (frame.height as usize) * 4);
    for px in rgb.chunks_exact(3) {
        rgba.push(px[0]);
        rgba.push(px[1]);
        rgba.push(px[2]);
        rgba.push(255);
    }

    LAST_WIDTH = frame.width;
    LAST_HEIGHT = frame.height;
    LAST_SLICES = frame.slice_count as u32;
    LAST_CODEC = detected as u32;
    LAST_CRC = crc32_ieee(data);
    LAST_RGBA = rgba;
    1
}

/// Verifies an FFV1 v3 configuration record CRC-32 checksum. Returns 1 if valid.
#[no_mangle]
pub unsafe extern "C" fn wasm_verify_ffv1_crc(ptr: *const u8, len: usize) -> u32 {
    if ptr.is_null() || len < 5 {
        return 0;
    }
    let data = slice::from_raw_parts(ptr, len);
    u32::from(ffv1::verify_config_record_crc(data))
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_rgba_ptr() -> *const u8 {
    let rgba = std::ptr::addr_of!(LAST_RGBA);
    (*rgba).as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_rgba_len() -> usize {
    let rgba = std::ptr::addr_of!(LAST_RGBA);
    (*rgba).len()
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_width() -> u32 {
    LAST_WIDTH
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_height() -> u32 {
    LAST_HEIGHT
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_slices() -> u32 {
    LAST_SLICES
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_codec() -> u32 {
    LAST_CODEC
}

#[no_mangle]
pub unsafe extern "C" fn wasm_last_crc() -> u32 {
    LAST_CRC
}
