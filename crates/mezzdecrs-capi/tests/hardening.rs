//! Hardening tests for `mezzdecrs-capi`: null pointers, bounds checks, and fuzz/truncated sweep.

use std::ffi::CStr;

use mezzdec::{
    mezzdecrs_decode_dnxhd, mezzdecrs_decode_ffv1, mezzdecrs_decode_prores,
    mezzdecrs_ffv1_verify_config_crc, mezzdecrs_free_frame, mezzdecrs_probe_codec,
    mezzdecrs_version, MezzDecFrame, MEZZDEC_ERR_INVALID_ARG, MEZZDEC_ERR_NULL, MEZZDEC_OK,
};

struct Xorshift64(u64);
impl Xorshift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf.iter_mut() {
            *b = (self.next_u64() & 0xFF) as u8;
        }
    }
}

#[test]
fn version_string_non_empty() {
    let v = unsafe { CStr::from_ptr(mezzdecrs_version()) };
    assert!(!v.to_str().unwrap().is_empty());
}

#[test]
fn null_and_zero_args_rejected_cleanly() {
    unsafe {
        mezzdecrs_free_frame(std::ptr::null_mut());
        assert_eq!(mezzdecrs_probe_codec(std::ptr::null(), 0), 0);
        assert_eq!(mezzdecrs_ffv1_verify_config_crc(std::ptr::null(), 0), 0);

        let mut out = MezzDecFrame::default();
        assert_eq!(mezzdecrs_decode_prores(std::ptr::null(), 10, &mut out), MEZZDEC_ERR_NULL);
        assert_eq!(mezzdecrs_decode_prores([0u8; 4].as_ptr(), 4, std::ptr::null_mut()), MEZZDEC_ERR_NULL);
        assert_eq!(mezzdecrs_decode_prores([0u8; 1].as_ptr(), 0, &mut out), MEZZDEC_ERR_INVALID_ARG);

        assert_eq!(mezzdecrs_decode_dnxhd(std::ptr::null(), 10, &mut out), MEZZDEC_ERR_NULL);
        assert_eq!(mezzdecrs_decode_dnxhd([0u8; 1].as_ptr(), 0, &mut out), MEZZDEC_ERR_INVALID_ARG);

        assert_eq!(
            mezzdecrs_decode_ffv1(std::ptr::null(), 10, [0u8; 10].as_ptr(), 10, 16, 16, &mut out),
            MEZZDEC_ERR_NULL
        );
        assert_eq!(
            mezzdecrs_decode_ffv1([0u8; 10].as_ptr(), 10, [0u8; 10].as_ptr(), 10, 0, 16, &mut out),
            MEZZDEC_ERR_INVALID_ARG
        );
        mezzdecrs_free_frame(&mut out);
    }
}

#[test]
fn truncated_and_fuzz_packet_safety_sweep() {
    let mut rng = Xorshift64(0xDEAD_BEEF_CAFE_BABE);
    let mut out = MezzDecFrame::default();

    // Random noise packets across lengths 0..=256.
    for len in 0..=256usize {
        let mut buf = vec![0u8; len];
        rng.fill(&mut buf);
        unsafe {
            let _ = mezzdecrs_probe_codec(buf.as_ptr(), buf.len());
            if len > 0 {
                let rc_pr = mezzdecrs_decode_prores(buf.as_ptr(), buf.len(), &mut out);
                if rc_pr == MEZZDEC_OK {
                    mezzdecrs_free_frame(&mut out);
                }
                let rc_dx = mezzdecrs_decode_dnxhd(buf.as_ptr(), buf.len(), &mut out);
                if rc_dx == MEZZDEC_OK {
                    mezzdecrs_free_frame(&mut out);
                }
                let rc_ff = mezzdecrs_decode_ffv1(
                    buf.as_ptr(),
                    buf.len(),
                    buf.as_ptr(),
                    buf.len(),
                    32,
                    32,
                    &mut out,
                );
                if rc_ff == MEZZDEC_OK {
                    mezzdecrs_free_frame(&mut out);
                }
            }
        }
    }

    // Mutated ProRes icpf headers with fuzz payloads.
    for _ in 0..128 {
        let mut pkt = vec![0u8; 200];
        rng.fill(&mut pkt);
        pkt[4..8].copy_from_slice(b"icpf");
        pkt[8..10].copy_from_slice(&148u16.to_be_bytes());
        pkt[16..18].copy_from_slice(&64u16.to_be_bytes());
        pkt[18..20].copy_from_slice(&64u16.to_be_bytes());
        unsafe {
            let rc = mezzdecrs_decode_prores(pkt.as_ptr(), pkt.len(), &mut out);
            if rc == MEZZDEC_OK {
                assert_eq!(out.width, 64);
                assert_eq!(out.height, 64);
                mezzdecrs_free_frame(&mut out);
            }
        }
    }

    // Mutated DNxHD headers with fuzz payloads.
    for _ in 0..128 {
        let mut pkt = vec![0u8; 700];
        rng.fill(&mut pkt);
        pkt[0..4].copy_from_slice(&[0x00, 0x00, 0x02, 0x80]);
        pkt[0x18..0x1A].copy_from_slice(&64u16.to_be_bytes());
        pkt[0x1A..0x1C].copy_from_slice(&64u16.to_be_bytes());
        unsafe {
            let rc = mezzdecrs_decode_dnxhd(pkt.as_ptr(), pkt.len(), &mut out);
            if rc == MEZZDEC_OK {
                assert_eq!(out.width, 64);
                assert_eq!(out.height, 64);
                mezzdecrs_free_frame(&mut out);
            }
        }
    }
}
