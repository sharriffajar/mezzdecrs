use std::ffi::c_char;
static V: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();
#[no_mangle] pub extern "C" fn mezzdecrs_version() -> *const c_char { V.as_ptr().cast() }
