//! Real-corpus verification, pure-Rust round-trip tests, and FPS benchmark for `mezzdecrs`.
//!
//! Covers multiple resolutions up to 1080p across:
//! - `mandelbrot` (256x128, 1280x720)
//! - `testsrc2` (256x128, 1280x720, 1920x1080)
//! - `rgbtestsrc` (256x128, 1280x720)
//! - high-entropy noise (256x128)
//! - real frame from `/root/video/rustren-showreel.mp4` (256x128, 1280x720)

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use mezzdecrs_core::bitstream::{ffv1_crc32, BitWriter};
use mezzdecrs_core::dnxhd::{decode_dnxhd_frame, parse_dnxhd_header};
use mezzdecrs_core::ffv1::{
    decode_ffv1_frame, ffv1_median_pred, Ffv1Coder, DEFAULT_STATE_TRANSITION,
};
use mezzdecrs_core::prores::{decode_prores_frame, parse_picture_header, parse_prores_header};

struct RefRangeCoder {
    low: i32,
    range: i32,
    outstanding_count: usize,
    outstanding_byte: i32,
    zero_state: [u8; 256],
    one_state: [u8; 256],
    buf: Vec<u8>,
}

impl RefRangeCoder {
    fn new() -> Self {
        let mut zero_state = [0u8; 256];
        let mut one_state = [0u8; 256];
        for i in 1..255 {
            one_state[i] = DEFAULT_STATE_TRANSITION[i].clamp(1, 255);
            zero_state[256 - i] = 0u8.wrapping_sub(one_state[i]).clamp(1, 255);
        }
        zero_state[1] = 1;
        one_state[255] = 255;
        Self {
            low: 0,
            range: 0xFF00,
            outstanding_count: 0,
            outstanding_byte: -1,
            zero_state,
            one_state,
            buf: Vec::new(),
        }
    }

    fn renorm(&mut self) {
        if self.range < 0x100 {
            if self.low < 0xFF00 {
                if self.outstanding_byte >= 0 {
                    self.buf.push(self.outstanding_byte as u8);
                }
                for _ in 0..self.outstanding_count {
                    self.buf.push(0xFF);
                }
                self.outstanding_count = 0;
                self.outstanding_byte = self.low >> 8;
            } else if self.low >= 0x10000 {
                if self.outstanding_byte >= 0 {
                    self.buf.push((self.outstanding_byte + 1) as u8);
                }
                for _ in 0..self.outstanding_count {
                    self.buf.push(0x00);
                }
                self.outstanding_count = 0;
                self.outstanding_byte = (self.low >> 8) & 0xFF;
            } else {
                self.outstanding_count += 1;
            }
            self.range <<= 8;
            self.low = (self.low & 0xFF) << 8;
        }
    }

    fn put_rac(&mut self, state: &mut u8, bit: bool) {
        let s = (*state as usize).clamp(1, 255);
        let range1 = ((self.range * s as i32) >> 8).clamp(1, self.range - 1);
        if !bit {
            self.range -= range1;
            *state = self.zero_state[s];
        } else {
            self.low += self.range - range1;
            self.range = range1;
            *state = self.one_state[s];
        }
        self.renorm();
    }

    fn put_symbol(&mut self, state: &mut [u8; 32], v: i32, is_signed: bool) {
        if v == 0 {
            self.put_rac(&mut state[0], true);
            return;
        }
        self.put_rac(&mut state[0], false);
        let a = v.unsigned_abs();
        let e = 31 - a.leading_zeros() as usize;
        let e_clamped = e.min(10);
        for st in state.iter_mut().skip(1).take(e_clamped) {
            self.put_rac(st, true);
        }
        let term = (1 + e_clamped).min(state.len() - 1);
        self.put_rac(&mut state[term], false);
        for i in (0..e).rev() {
            let idx = (22 + i).min(state.len() - 1);
            self.put_rac(&mut state[idx], ((a >> i) & 1) != 0);
        }
        if is_signed {
            let sign_idx = (11 + e_clamped).min(state.len() - 1);
            self.put_rac(&mut state[sign_idx], v < 0);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.range = 0xFF;
        self.low += 0xFF;
        self.renorm();
        self.range = 0xFF;
        self.renorm();
        if self.outstanding_byte >= 0 {
            self.buf.push(self.outstanding_byte as u8);
        }
        for _ in 0..self.outstanding_count {
            self.buf.push(0xFF);
        }
        self.buf
    }
}

fn put_golomb_rice(bw: &mut BitWriter, v: i32, k: u32) {
    let u = if v >= 0 {
        (v as u32) << 1
    } else {
        ((-v as u32) << 1) - 1
    };
    let q = u >> k;
    let r = u & ((1u32 << k) - 1);
    if q < 16 {
        for _ in 0..q {
            bw.put_bit(false);
        }
        bw.put_bit(true);
        if k > 0 {
            bw.put_bits(k, r);
        }
    } else {
        for _ in 0..16 {
            bw.put_bit(false);
        }
        bw.put_bits(8, u & 0xFF);
    }
}

#[allow(clippy::too_many_arguments)]
fn ref_encode_ffv1(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    w: usize,
    h: usize,
    coder: Ffv1Coder,
    nh: usize,
    nv: usize,
) -> (Vec<u8>, Vec<u8>) {
    let mut cfg_rc = RefRangeCoder::new();
    let mut st = [128u8; 32];
    cfg_rc.put_symbol(&mut st, 3, false);
    cfg_rc.put_symbol(&mut st, 4, false);
    cfg_rc.put_symbol(&mut st, coder as i32, false);
    cfg_rc.put_symbol(&mut st, 0, false);
    cfg_rc.put_symbol(&mut st, 8, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    cfg_rc.put_symbol(&mut st, 0, false);
    cfg_rc.put_symbol(&mut st, (nh - 1) as i32, false);
    cfg_rc.put_symbol(&mut st, (nv - 1) as i32, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    cfg_rc.put_symbol(&mut st, 1, false);
    let mut config_record = cfg_rc.finish();
    let crc = ffv1_crc32(&config_record);
    config_record.extend_from_slice(&crc.to_be_bytes());

    let cw = w.div_ceil(2);
    let ch = h.div_ceil(2);
    let mut frame_data = Vec::new();
    for sy in 0..nv {
        let y0 = (h * sy) / nv;
        let y1 = (h * (sy + 1)) / nv;
        let cy0 = y0 >> 1;
        let cy1 = y1.div_ceil(2).min(ch);
        for sx in 0..nh {
            let x0 = (w * sx) / nh;
            let x1 = (w * (sx + 1)) / nh;
            let cx0 = x0 >> 1;
            let cx1 = x1.div_ceil(2).min(cw);
            let mut rc = RefRangeCoder::new();
            let mut bw = BitWriter::new();
            let mut hdr_st = [128u8; 32];
            rc.put_symbol(&mut hdr_st, sx as i32, false);
            rc.put_symbol(&mut hdr_st, sy as i32, false);
            rc.put_symbol(&mut hdr_st, (x1 - x0) as i32, false);
            rc.put_symbol(&mut hdr_st, (y1 - y0) as i32, false);

            for (plane, stride, px0, py0, sw, sh) in [
                (y, w, x0, y0, x1 - x0, y1 - y0),
                (u, cw, cx0, cy0, cx1 - cx0, cy1 - cy0),
                (v, cw, cx0, cy0, cx1 - cx0, cy1 - cy0),
            ] {
                let mut pst = [128u8; 32];
                let mut prev_cur = 0i32;
                for lx in 0..sw {
                    let cur = i32::from(plane[py0 * stride + px0 + lx]);
                    let mut diff = cur - prev_cur;
                    if diff > 127 {
                        diff -= 256;
                    } else if diff < -128 {
                        diff += 256;
                    }
                    match coder {
                        Ffv1Coder::RangeDefault => rc.put_symbol(&mut pst, diff, true),
                        Ffv1Coder::GolombRice => put_golomb_rice(&mut bw, diff, 2),
                    }
                    prev_cur = cur;
                }
                for ly in 1..sh {
                    let yy = py0 + ly;
                    let mut left = i32::from(plane[yy * stride + px0]);
                    let mut tl = i32::from(plane[(yy - 1) * stride + px0]);
                    let mut diff0 = left - tl;
                    if diff0 > 127 {
                        diff0 -= 256;
                    } else if diff0 < -128 {
                        diff0 += 256;
                    }
                    match coder {
                        Ffv1Coder::RangeDefault => rc.put_symbol(&mut pst, diff0, true),
                        Ffv1Coder::GolombRice => put_golomb_rice(&mut bw, diff0, 2),
                    }
                    for lx in 1..sw {
                        let cur = i32::from(plane[yy * stride + px0 + lx]);
                        let top = i32::from(plane[(yy - 1) * stride + px0 + lx]);
                        let pred = ffv1_median_pred(left, top, tl);
                        let mut diff = cur - pred;
                        if diff > 127 {
                            diff -= 256;
                        } else if diff < -128 {
                            diff += 256;
                        }
                        match coder {
                            Ffv1Coder::RangeDefault => rc.put_symbol(&mut pst, diff, true),
                            Ffv1Coder::GolombRice => put_golomb_rice(&mut bw, diff, 2),
                        }
                        left = cur;
                        tl = top;
                    }
                }
            }

            let mut slice_bytes = rc.finish();
            if matches!(coder, Ffv1Coder::GolombRice) {
                slice_bytes.extend_from_slice(&bw.finish());
            }
            let sz = slice_bytes.len() as u32;
            slice_bytes.push(((sz >> 16) & 0xFF) as u8);
            slice_bytes.push(((sz >> 8) & 0xFF) as u8);
            slice_bytes.push((sz & 0xFF) as u8);
            slice_bytes.push(0);
            let scrc = ffv1_crc32(&slice_bytes);
            slice_bytes.extend_from_slice(&scrc.to_be_bytes());
            frame_data.extend_from_slice(&slice_bytes);
        }
    }
    (config_record, frame_data)
}

fn mae_psnr_u8(ref_p: &[u8], dec_p: &[u8]) -> (f64, f64) {
    let n = ref_p.len().min(dec_p.len());
    if n == 0 {
        return (0.0, f64::INFINITY);
    }
    let mut sum_abs = 0.0f64;
    let mut sum_sq = 0.0f64;
    for i in 0..n {
        let d = f64::from(ref_p[i]) - f64::from(dec_p[i]);
        sum_abs += d.abs();
        sum_sq += d * d;
    }
    let mae = sum_abs / n as f64;
    let mse = sum_sq / n as f64;
    let psnr = if mse == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (255.0 * 255.0 / mse).log10()
    };
    (mae, psnr)
}

fn ffmpeg_capture(args: &[&str]) -> Option<Vec<u8>> {
    let out = Command::new("ffmpeg").args(args).output().ok()?;
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
}

fn ffmpeg_decode_y_u8(pkt: &[u8], codec: &str, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut child = Command::new("ffmpeg")
        .args([
            "-loglevel",
            "error",
            "-f",
            codec,
            "-i",
            "pipe:0",
            "-pix_fmt",
            "yuv422p",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(pkt);
    }
    let out = child.wait_with_output().ok()?;
    let y_len = (w * h) as usize;
    if out.status.success() && out.stdout.len() >= y_len {
        Some(out.stdout[..y_len].to_vec())
    } else {
        None
    }
}

fn run_corpus_case(label: &str, input_args: &[&str], w: u32, h: u32, iters: usize) {
    println!("\n=== Corpus: {label} ({w}x{h}) ===");
    let size_s = format!("{w}x{h}");
    let scale_s = format!("scale={w}:{h}");

    // 1. FFV1 v3 RangeCoder & Golomb-Rice pure-Rust lossless round-trip.
    let mut yuv_args: Vec<&str> = vec!["-loglevel", "error"];
    yuv_args.extend_from_slice(input_args);
    yuv_args.extend_from_slice(&[
        "-frames:v",
        "1",
        "-vf",
        &scale_s,
        "-pix_fmt",
        "yuv420p",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);
    if let Some(raw) = ffmpeg_capture(&yuv_args) {
        let y_len = (w * h) as usize;
        let c_len = y_len / 4;
        if raw.len() >= y_len + c_len * 2 {
            let y = &raw[..y_len];
            let u = &raw[y_len..y_len + c_len];
            let v = &raw[y_len + c_len..y_len + c_len * 2];

            for (name, coder) in [
                ("FFV1 v3 RangeCoder", Ffv1Coder::RangeDefault),
                ("FFV1 v3 Golomb-Rice", Ffv1Coder::GolombRice),
            ] {
                let (cfg, pkt) = ref_encode_ffv1(y, u, v, w as usize, h as usize, coder, 2, 2);
                let t0 = Instant::now();
                let mut dec = None;
                for _ in 0..iters {
                    dec = Some(decode_ffv1_frame(&cfg, &pkt, w, h).expect("ffv1 decode failed"));
                }
                let fps = iters as f64 / t0.elapsed().as_secs_f64();
                let (dy, du, dv) = dec.unwrap().to_yuv8();
                let (mae_y, psnr_y) = mae_psnr_u8(y, &dy);
                let (mae_u, _) = mae_psnr_u8(u, &du);
                let (mae_v, _) = mae_psnr_u8(v, &dv);
                println!(
                    "  [{name}] pkt={}B | Y MAE={mae_y:.4} PSNR={psnr_y:.2} dB | U MAE={mae_u:.4} V MAE={mae_v:.4} | {fps:.1} FPS",
                    pkt.len()
                );
            }
        }
    }

    // 2. FFmpeg prores_ks -> mezzdecrs decode + honest PSNR/MAE vs FFmpeg decode.
    let mut pr_args: Vec<&str> = vec!["-loglevel", "error"];
    pr_args.extend_from_slice(input_args);
    pr_args.extend_from_slice(&[
        "-frames:v",
        "1",
        "-vf",
        &scale_s,
        "-c:v",
        "prores_ks",
        "-profile:v",
        "2",
        "-pix_fmt",
        "yuv422p10le",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);
    if let Some(pr_pkt) = ffmpeg_capture(&pr_args) {
        let hdr = parse_prores_header(&pr_pkt).expect("prores header parse failed");
        let pic = parse_picture_header(&pr_pkt, &hdr).expect("prores pic header failed");
        let t0 = Instant::now();
        let mut frame = None;
        for _ in 0..iters {
            frame = Some(decode_prores_frame(&pr_pkt).expect("prores decode failed"));
        }
        let fps = iters as f64 / t0.elapsed().as_secs_f64();
        let f = frame.unwrap();
        let (dy, _, _) = f.to_yuv8();
        let ref_note = if let Some(ref_y) = ffmpeg_decode_y_u8(&pr_pkt, "rawvideo", w, h) {
            let (mae, psnr) = mae_psnr_u8(&ref_y, &dy);
            format!("Y MAE={mae:.2} PSNR={psnr:.2} dB")
        } else {
            "ref-decode n/a".to_string()
        };
        println!(
            "  [ProRes 422 icpf] pkt={}B | creator={:?} {}x{} slices={} | {ref_note} | {fps:.1} FPS",
            pr_pkt.len(),
            std::str::from_utf8(&hdr.creator).unwrap_or("????"),
            f.width,
            f.height,
            pic.num_slices
        );
    }

    // 3. FFmpeg dnxhr_sq -> mezzdecrs decode + honest PSNR/MAE vs FFmpeg decode.
    let mut dx_args: Vec<&str> = vec!["-loglevel", "error"];
    dx_args.extend_from_slice(input_args);
    dx_args.extend_from_slice(&[
        "-frames:v",
        "1",
        "-s",
        &size_s,
        "-c:v",
        "dnxhd",
        "-profile:v",
        "dnxhr_sq",
        "-pix_fmt",
        "yuv422p",
        "-f",
        "dnxhd",
        "pipe:1",
    ]);
    if let Some(dx_pkt) = ffmpeg_capture(&dx_args) {
        let hdr = parse_dnxhd_header(&dx_pkt).expect("dnxhd header parse failed");
        let t0 = Instant::now();
        let mut frame = None;
        for _ in 0..iters {
            frame = Some(decode_dnxhd_frame(&dx_pkt).expect("dnxhd decode failed"));
        }
        let fps = iters as f64 / t0.elapsed().as_secs_f64();
        let f = frame.unwrap();
        let (dy, _, _) = f.to_yuv8();
        let ref_note = if let Some(ref_y) = ffmpeg_decode_y_u8(&dx_pkt, "dnxhd", w, h) {
            let (mae, psnr) = mae_psnr_u8(&ref_y, &dy);
            format!("Y MAE={mae:.2} PSNR={psnr:.2} dB")
        } else {
            "ref-decode n/a".to_string()
        };
        let prof = hdr.cid_info.map(|c| c.profile).unwrap_or("unknown");
        println!(
            "  [DNxHR SQ 0x00000280] pkt={}B | CID={} ({prof}) {}x{} slices={} | {ref_note} | {fps:.1} FPS",
            dx_pkt.len(),
            hdr.cid,
            f.width,
            f.height,
            f.slice_count
        );
    }
}

fn run_high_entropy_noise(w: u32, h: u32) {
    println!("\n=== Corpus: high-entropy-noise ({w}x{h}) ===");
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u8 = || -> u8 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state & 0xFF) as u8
    };
    let y_len = (w * h) as usize;
    let c_len = y_len / 4;
    let y: Vec<u8> = (0..y_len).map(|_| next_u8()).collect();
    let u: Vec<u8> = (0..c_len).map(|_| next_u8()).collect();
    let v: Vec<u8> = (0..c_len).map(|_| next_u8()).collect();

    for (name, coder) in [
        ("FFV1 v3 RangeCoder", Ffv1Coder::RangeDefault),
        ("FFV1 v3 Golomb-Rice", Ffv1Coder::GolombRice),
    ] {
        let (cfg, pkt) = ref_encode_ffv1(&y, &u, &v, w as usize, h as usize, coder, 2, 2);
        let iters = 20usize;
        let t0 = Instant::now();
        let mut dec = None;
        for _ in 0..iters {
            dec = Some(decode_ffv1_frame(&cfg, &pkt, w, h).expect("ffv1 noise decode failed"));
        }
        let fps = iters as f64 / t0.elapsed().as_secs_f64();
        let (dy, du, dv) = dec.unwrap().to_yuv8();
        let (mae_y, psnr_y) = mae_psnr_u8(&y, &dy);
        let (mae_u, _) = mae_psnr_u8(&u, &du);
        let (mae_v, _) = mae_psnr_u8(&v, &dv);
        println!(
            "  [{name}] pkt={}B | Y MAE={mae_y:.4} PSNR={psnr_y:.2} dB | U MAE={mae_u:.4} V MAE={mae_v:.4} | {fps:.1} FPS",
            pkt.len()
        );
    }
}

fn main() {
    println!("mezzdecrs-diff-test Phase 2 & 3 (vdec-mezzanine)");
    run_corpus_case("mandelbrot", &["-f", "lavfi", "-i", "mandelbrot=size=256x128:rate=1"], 256, 128, 40);
    run_corpus_case("mandelbrot-720p", &["-f", "lavfi", "-i", "mandelbrot=size=1280x720:rate=1"], 1280, 720, 5);
    run_corpus_case("testsrc2", &["-f", "lavfi", "-i", "testsrc2=size=256x128:rate=1"], 256, 128, 40);
    run_corpus_case("testsrc2-720p", &["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=1"], 1280, 720, 5);
    run_corpus_case("testsrc2-1080p", &["-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=1"], 1920, 1080, 3);
    run_corpus_case("rgbtestsrc", &["-f", "lavfi", "-i", "rgbtestsrc=size=256x128:rate=1"], 256, 128, 40);
    run_corpus_case("rgbtestsrc-720p", &["-f", "lavfi", "-i", "rgbtestsrc=size=1280x720:rate=1"], 1280, 720, 5);
    run_high_entropy_noise(256, 128);
    let showreel = "/root/video/rustren-showreel.mp4";
    if Path::new(showreel).exists() {
        run_corpus_case("rustren-showreel.mp4", &["-i", showreel], 256, 128, 40);
        run_corpus_case("rustren-showreel-720p", &["-i", showreel], 1280, 720, 5);
    } else {
        println!("\n(skipping {showreel}: file not found)");
    }
}
