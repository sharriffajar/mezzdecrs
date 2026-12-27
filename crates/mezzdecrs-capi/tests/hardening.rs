//! Hardening tests for `mezzdecrs-capi`: null pointers, bounds checks, and
//! a 5,000-case malformed/truncated packet fuzz sweep across all 3 decoders.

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
fn fuzz_5000_cases_all_three_decoders() {
    let mut rng = Xorshift64(0xDEAD_BEEF_CAFE_BABE);
    let mut out = MezzDecFrame::default();
    let mut total_cases = 0usize;

    // 1. 1,000 random noise packets across lengths 0..=512 (probed across all 3 decoders).
    for i in 0..1000usize {
        let len = (i * 17) % 513;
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
        total_cases += 1;
    }

    // 2. 1,500 mutated/truncated ProRes icpf packets.
    for i in 0..1500usize {
        let len = 16 + (i * 31) % 360;
        let mut pkt = vec![0u8; len];
        rng.fill(&mut pkt);
        if len >= 10 {
            pkt[4..8].copy_from_slice(b"icpf");
            let hdr_sz = if i % 5 == 0 {
                0xFFFFu16
            } else {
                148u16
            };
            pkt[8..10].copy_from_slice(&hdr_sz.to_be_bytes());
        }
        if len >= 20 {
            let w = if i % 7 == 0 { 65_500u16 } else { 64u16 };
            let h = if i % 11 == 0 { 0u16 } else { 64u16 };
            pkt[16..18].copy_from_slice(&w.to_be_bytes());
            pkt[18..20].copy_from_slice(&h.to_be_bytes());
        }
        unsafe {
            let rc = mezzdecrs_decode_prores(pkt.as_ptr(), pkt.len(), &mut out);
            if rc == MEZZDEC_OK {
                mezzdecrs_free_frame(&mut out);
            }
        }
        total_cases += 1;
    }

    // 3. 1,500 mutated/truncated DNxHD/DNxHR packets.
    for i in 0..1500usize {
        let len = 16 + (i * 29) % 800;
        let mut pkt = vec![0u8; len];
        rng.fill(&mut pkt);
        if len >= 4 {
            pkt[0..4].copy_from_slice(&[0x00, 0x00, 0x02, 0x80]);
        }
        if len >= 0x1C {
            let h = if i % 9 == 0 { 60_000u16 } else { 64u16 };
            let w = if i % 13 == 0 { 0u16 } else { 64u16 };
            pkt[0x18..0x1A].copy_from_slice(&h.to_be_bytes());
            pkt[0x1A..0x1C].copy_from_slice(&w.to_be_bytes());
        }
        if len >= 0x2C {
            pkt[0x28..0x2C].copy_from_slice(&1273u32.to_be_bytes());
        }
        unsafe {
            let rc = mezzdecrs_decode_dnxhd(pkt.as_ptr(), pkt.len(), &mut out);
            if rc == MEZZDEC_OK {
                mezzdecrs_free_frame(&mut out);
            }
        }
        total_cases += 1;
    }

    // 4. 1,000 mutated/truncated FFV1 v3 config + slice packets.
    for i in 0..1000usize {
        let cfg_len = 4 + (i % 32);
        let frm_len = 4 + ((i * 19) % 256);
        let mut cfg = vec![0u8; cfg_len];
        let mut frm = vec![0u8; frm_len];
        rng.fill(&mut cfg);
        rng.fill(&mut frm);
        let w = if i % 17 == 0 { 0u32 } else { 32u32 };
        let h = if i % 19 == 0 { 0u32 } else { 32u32 };
        unsafe {
            let _ = mezzdecrs_ffv1_verify_config_crc(cfg.as_ptr(), cfg.len());
            let rc = mezzdecrs_decode_ffv1(
                cfg.as_ptr(),
                cfg.len(),
                frm.as_ptr(),
                frm.len(),
                w,
                h,
                &mut out,
            );
            if rc == MEZZDEC_OK {
                mezzdecrs_free_frame(&mut out);
            }
        }
        total_cases += 1;
    }

    assert_eq!(total_cases, 5000);
}
