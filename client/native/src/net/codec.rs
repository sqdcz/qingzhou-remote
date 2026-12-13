//! JPEG 比较连续采集的 RGBA 帧，将变化的 16×16 块合并为至多四个矩形。
//! 变化分布过散或面积超过 55% 时发送整幅图像。清晰档 JPEG 使用 4:4:4，
//! 流畅、均衡档使用 4:2:0。H.264 由 OpenH264 对整屏进行帧间编码。

use qzoj_proto::{VideoFrame, CODEC_H264, CODEC_JPEG};

use crate::platform::RawFrame;

/// 16 像素一格，太小了判断次数多，太大了漏画
const BLOCK: u32 = 16;
/// 变化块占比超过整屏这个比例就直接发全帧
const FULL_FRAME_RATIO: f32 = 0.55;
/// 一帧最多切出几块。再多就不划算：每块都有独立的 JPEG 头开销，
/// 而且主控端要逐块解码贴图
const MAX_RECTS: usize = 4;

#[path = "adaptive_video.rs"]
mod adaptive_video;
use adaptive_video::AdaptiveVideo;
pub(super) use adaptive_video::CapturePacer;

pub struct Encoder {
    adaptive: Option<AdaptiveVideo>,
    /// 上一帧 RGBA，用来做差分与"完全没变就不发"的判断
    prev: Option<RawFrame>,
    seq: u32,
    /// 画质 0=流畅 1=均衡 2=清晰
    pub quality: u8,
    /// 实际使用的编码（由握手协商决定）：`CODEC_JPEG` 或 `CODEC_H264`
    pub codec: u8,
    /// 目标帧率。抓屏循环按它算间隔，主控端可以实时调
    pub fps: u32,
    /// Explicit longest edge and video kbps requested by a beta.8 viewer.
    pub custom: Option<(u16, u32)>,
    /// H.264 编码器（懒创建：切到 H.264 才付这份开销）
    h264: Option<H264Enc>,
}

impl Encoder {
    pub fn with_codec(codec: u8, quality: u8) -> Self {
        Self { adaptive: None, prev: None, seq: 0, quality, codec, fps: 30, custom: None, h264: None }
    }

    pub fn disable_adaptation(&mut self) { self.adaptive = None; }

    pub fn set_video_mode(&mut self, mode: u8) {
        if let Some((edge, kbps)) = self.custom {
            self.adaptive = AdaptiveVideo::new(mode, edge, kbps, self.fps);
        }
    }

    pub fn observe_backpressure(&mut self, blocked: bool, now: std::time::Instant) -> bool {
        if let Some((edge, kbps, fps)) = self.adaptive.as_mut().and_then(|a| a.observe(blocked, now)) {
            self.custom = Some((edge, kbps));
            self.fps = fps;
            self.reset();
            return true;
        }
        false
    }

    /// 尺寸变了就扔掉参考帧，下次一定发关键帧
    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// 编码一帧，返回这一帧要发的若干帧；空表示整屏没有变化，不用发。
    ///
    /// 两条路径差别很大：
    /// - **JPEG**：逐帧帧内编码，靠切矩形省流量。一个矩形一个 `VideoFrame`。
    /// - **H.264**：帧间预测，整屏一帧就够——P 帧只描述"和上一帧的差"，
    ///   静态画面几乎不花钱。所以不再切脏区，但会先比一遍内存，
    ///   完全相同就干脆不编码也不发。
    pub fn encode(&mut self, frame: RawFrame, force_key: bool) -> Vec<VideoFrame> {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) != (frame.pixels.len() / 4) as u64 {
            return Vec::new();
        }
        let edge = self.custom.map(|(edge, _)| u32::from(edge)).unwrap_or(match self.quality {
            0 => 1280, 1 => 1920, _ => qzoj_proto::VIDEO_MAX_EDGE,
        });
        let mut scale = (edge as f64 / w.max(h) as f64).min(
            (qzoj_proto::VIDEO_MAX_PIXELS as f64 / (w as f64 * h as f64)).sqrt());
        if self.custom.is_none() {
            // beta.7 peers expect one codec and a single complete keyframe.
            scale = scale.min(3840.0 / w.max(h) as f64).min(2160.0 / w.min(h) as f64);
        }
        let frame = if scale < 1.0 {
            resize_rgba(frame, ((w as f64 * scale) as usize).max(2) & !1,
                        ((h as f64 * scale) as usize).max(2) & !1)
        } else { frame };
        if self.codec == CODEC_H264 && frame.width.max(frame.height) <= 3840 && frame.width.min(frame.height) <= 2160 {
            return self.encode_h264(frame, force_key);
        }
        // OpenH264 level 5.2 stops at 4K. Custom-capable peers also decode JPEG rectangles.
        let force_key = self.h264.take().is_some() || force_key;

        let (sw, sh) = (frame.width, frame.height);
        let key = force_key || self.prev.is_none();

        if !key {
            let prev = self.prev.as_ref().expect("key=false 时必有参考帧");
            if prev.width == sw && prev.height == sh {
                match dirty_rects(&prev.pixels, &frame.pixels, sw, sh) {
                    None => {
                        // 完全没动：只更新参考帧，不产生流量
                        self.prev = Some(frame);
                        return Vec::new();
                    }
                    Some(rects) => {
                        self.prev = None;
                        let out: Vec<VideoFrame> = rects
                            .iter()
                            .flat_map(|&(x, y, w, h)| self.jpeg_tiles(&frame, x, y, w, h, false))
                            .collect();
                        self.prev = Some(frame);
                        return out;
                    }
                }
            }
            // 尺寸变了：整屏重发关键帧
        }

        self.prev = None;
        let tiles = self.jpeg_tiles(&frame, 0, 0, sw, sh, true);
        self.prev = Some(frame);
        tiles
    }

    fn encode_h264(&mut self, frame: RawFrame, force_key: bool) -> Vec<VideoFrame> {
        let (sw, sh) = (frame.width, frame.height);

        let pw = (sw as usize + 1) & !1;
        let ph = (sh as usize + 1) & !1;
        let bitrate = self.custom.map(|(_, kbps)| kbps * 1000).unwrap_or_else(|| bitrate_for(self.quality, pw, ph));
        let rebuild = self.h264.as_ref().map(|h| (h.w, h.h, h.quality, h.fps, h.bitrate))
            != Some((pw, ph, self.quality, self.fps, bitrate));
        let key = force_key || rebuild || self.prev.is_none();

        // 新编码器需要先发送关键帧，即使画面没有变化。
        if !key {
            if let Some(p) = self.prev.as_ref() {
                if p.width == sw && p.height == sh && p.pixels == frame.pixels {
                    return Vec::new();
                }
            }
        }

        if rebuild {
            self.h264 = None;
            match H264Enc::new(pw, ph, self.quality, self.fps, bitrate, self.custom.is_some()) {
                Ok(h) => self.h264 = Some(h),
                Err(e) if self.custom.is_none() => {
                    crate::app::log_line(&format!("H.264 编码器启动失败：{e}"));
                    return Vec::new();
                }
                Err(e) => {
                    // 编码器起不来（内存不足等）就退回 JPEG，别让会话直接黑掉
                    crate::app::log_line(&format!("H.264 编码器启动失败（{e}），本帧退回 JPEG"));
                    self.codec = CODEC_JPEG;
                    return self.encode(frame, true);
                }
            }
        }
        let enc = self.h264.as_mut().expect("上面刚确保有编码器");

        let data = match enc.push(&frame.pixels, sw as usize, sh as usize, key) {
            Ok(d) => d,
            Err(e) => {
                crate::app::log_line(&format!("H.264 编码失败：{e}"));
                Vec::new()
            }
        };
        if data.is_empty() {
            if key { self.prev = None; }
            return Vec::new();
        }
        self.prev = Some(frame);
        self.seq = self.seq.wrapping_add(1);
        vec![VideoFrame {
            seq: self.seq,
            x: 0,
            y: 0,
            w: sw,
            h: sh,
            screen_w: sw,
            screen_h: sh,
            data,
            key,
        }]
    }

    fn jpeg_tiles(&mut self, frame: &RawFrame, x: u32, y: u32, w: u32, h: u32, key: bool) -> Vec<VideoFrame> {
        // Keep beta.7 keyframes whole; newer peers can rebuild larger canvases in strips.
        if self.custom.is_none() || u64::from(w) * u64::from(h) <= 2048 * 1080 {
            return vec![self.finish(frame, x, y, w, h, key)];
        }
        let key = key || (x == 0 && y == 0 && w == frame.width && h == frame.height);
        let mut tiles = Vec::new();
        for dy in (0..h).step_by(1080) {
            for dx in (0..w).step_by(2048) {
                tiles.push(self.finish(frame, x + dx, y + dy, (w - dx).min(2048),
                    (h - dy).min(1080), key && dx == 0 && dy == 0));
            }
        }
        tiles
    }

    fn finish(&mut self, frame: &RawFrame, x: u32, y: u32, w: u32, h: u32, key: bool) -> VideoFrame {
        self.seq = self.seq.wrapping_add(1);
        let data = encode_jpeg(frame, x, y, w, h, self.quality);
        VideoFrame {
            seq: self.seq,
            x,
            y,
            w,
            h,
            screen_w: frame.width,
            screen_h: frame.height,
            data,
            key,
        }
    }
}

/// 找出所有变化的紧凑矩形；整屏没变化返回 `None`。
///
/// 做法：先按 16 像素块标出变化格，再按光栅顺序贪心生长矩形——
/// 先向右吃满连续的变化块，再整段向下延伸。切出的矩形互不重叠。
fn dirty_rects(a: &[u8], b: &[u8], w: u32, h: u32) -> Option<Vec<(u32, u32, u32, u32)>> {
    let bx = w.div_ceil(BLOCK) as usize;
    let by = h.div_ceil(BLOCK) as usize;
    let mut mask = vec![false; bx * by];
    let mut changed = 0usize;

    for cy in 0..by {
        for cx in 0..bx {
            let x0 = cx as u32 * BLOCK;
            let y0 = cy as u32 * BLOCK;
            let x1 = (x0 + BLOCK).min(w);
            let y1 = (y0 + BLOCK).min(h);
            if block_differs(a, b, w, x0, y0, x1, y1) {
                mask[cy * bx + cx] = true;
                changed += 1;
            }
        }
    }
    if changed == 0 {
        return None;
    }

    // 变化太散就不值得差分，直接整屏
    if (changed as f32) > (bx * by) as f32 * FULL_FRAME_RATIO {
        return Some(vec![(0, 0, w, h)]);
    }

    let mut rects: Vec<(u32, u32, u32, u32)> = Vec::new();
    for cy in 0..by {
        for cx in 0..bx {
            if !mask[cy * bx + cx] {
                continue;
            }
            // 向右吃满连续变化块
            let mut rx = cx;
            while rx + 1 < bx && mask[cy * bx + rx + 1] {
                rx += 1;
            }
            // 整段都能向下延伸才继续
            let mut ry = cy;
            'grow: while ry + 1 < by {
                for x in cx..=rx {
                    if !mask[(ry + 1) * bx + x] {
                        break 'grow;
                    }
                }
                ry += 1;
            }
            for y in cy..=ry {
                for x in cx..=rx {
                    mask[y * bx + x] = false;
                }
            }
            let x0 = cx as u32 * BLOCK;
            let y0 = cy as u32 * BLOCK;
            let x1 = ((rx as u32 + 1) * BLOCK).min(w);
            let y1 = ((ry as u32 + 1) * BLOCK).min(h);
            rects.push((x0, y0, x1 - x0, y1 - y0));

            // 块数超上限：拆得太碎反而更费流量，整屏一次发掉
            if rects.len() > MAX_RECTS {
                return Some(vec![(0, 0, w, h)]);
            }
        }
    }

    // 总面积太大也整屏发，省得对端拼 4 块
    let total: u64 = rects.iter().map(|&(_, _, rw, rh)| rw as u64 * rh as u64).sum();
    if total as f32 > (w * h) as f32 * FULL_FRAME_RATIO {
        return Some(vec![(0, 0, w, h)]);
    }
    Some(rects)
}

/// 按最大宽度等比降采样，宽高补齐到偶数（H.264 色度采样要求）。
/// 缩小超过两倍时按面积加权，较小的缩放沿用双线性采样。
#[cfg(test)]
fn downscale_rgba(src: RawFrame, max_w: u32) -> RawFrame {
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = (max_w as usize).max(2) & !1;
    let dh = ((sh as f64 * dw as f64 / sw as f64).round() as usize).max(2) & !1;
    resize_rgba(src, dw, dh)
}

fn resize_rgba(src: RawFrame, dw: usize, dh: usize) -> RawFrame {
    let (sw, sh) = (src.width as usize, src.height as usize);
    let mut out = vec![0u8; dw * dh * 4];
    // At reductions beyond 2:1, a bilinear sample skips whole rows/columns.
    // Integrate each source pixel's overlap with the destination footprint.
    if sw > 2 * dw || sh > 2 * dh {
        let spans = |src: usize, dst: usize| -> Vec<Vec<(usize, u64)>> {
            (0..dst).map(|i| {
                let (a, b) = (i * src, (i + 1) * src);
                (a / dst..b.div_ceil(dst)).map(|j| {
                    (j, (b.min((j + 1) * dst) - a.max(j * dst)) as u64)
                }).collect()
            }).collect()
        };
        let columns = spans(sw, dw);
        let rows = spans(sh, dh);
        let area = (sw * sh) as u64;
        for (y, ys) in rows.iter().enumerate() {
            for (x, xs) in columns.iter().enumerate() {
                let mut sum = [0u64; 4];
                for &(sy, wy) in ys {
                    for &(sx, wx) in xs {
                        let i = (sy * sw + sx) * 4;
                        for c in 0..4 { sum[c] += src.pixels[i + c] as u64 * wx * wy; }
                    }
                }
                let d = (y * dw + x) * 4;
                for c in 0..4 { out[d + c] = ((sum[c] + area / 2) / area) as u8; }
            }
        }
        return RawFrame { width: dw as u32, height: dh as u32, pixels: out };
    }
    // 每一行使用相同的水平采样位置和权重。
    let columns: Vec<_> = (0..dw)
        .map(|x| {
            let sx = (x as f64 + 0.5) * sw as f64 / dw as f64 - 0.5;
            let x0 = sx.floor().max(0.0) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = (sx - x0 as f64).clamp(0.0, 1.0) as f32;
            (x0, x1, fx)
        })
        .collect();
    for y in 0..dh {
        let sy = (y as f64 + 0.5) * sh as f64 / dh as f64 - 0.5;
        let y0 = sy.floor().max(0.0) as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = (sy - y0 as f64).clamp(0.0, 1.0) as f32;
        for (x, &(x0, x1, fx)) in columns.iter().enumerate() {
            let i00 = (y0 * sw + x0) * 4;
            let i10 = (y0 * sw + x1) * 4;
            let i01 = (y1 * sw + x0) * 4;
            let i11 = (y1 * sw + x1) * 4;
            let d = (y * dw + x) * 4;
            for c in 0..4 {
                let a = src.pixels[i00 + c] as f32;
                let b = src.pixels[i10 + c] as f32;
                let c0 = src.pixels[i01 + c] as f32;
                let d0 = src.pixels[i11 + c] as f32;
                let top = a + (b - a) * fx;
                let bot = c0 + (d0 - c0) * fx;
                out[d + c] = (top + (bot - top) * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    RawFrame { width: dw as u32, height: dh as u32, pixels: out }
}

/* ==========================================================================
   H.264 编码器封装
   ========================================================================== */

/// 画质档位换算成码率（bps）。以 1080p 为基准，按像素数等比缩放。
fn bitrate_for(quality: u8, w: usize, h: usize) -> u32 {
    let base: u32 = match quality {
        0 => 1_200_000,
        1 => 2_500_000,
        _ => 5_000_000,
    };
    let scale = (w * h) as f64 / (1920.0 * 1080.0);
    ((base as f64 * scale) as u32).max(400_000)
}

/// openh264 的一层薄封装：屏蔽 RGBA→YUV 转换与尺寸对齐的细节。
struct H264Enc {
    enc: openh264::encoder::Encoder,
    w: usize,
    h: usize,
    quality: u8,
    fps: u32,
    bitrate: u32,
    /// RGBA → RGB 的复用缓冲，别每帧都分配几兆
    rgb: Vec<u8>,
    yuv: openh264::formats::YUVBuffer,
    configured_quality: bool,
}

impl H264Enc {
    fn new(w: usize, h: usize, quality: u8, fps: u32, bitrate: u32, rate_limited: bool) -> Result<Self, String> {
        use openh264::encoder::{Encoder, EncoderConfig};
        use openh264::OpenH264API;

        let cfg = EncoderConfig::new()
            .rate_control_mode(openh264::encoder::RateControlMode::Bitrate)
            .set_bitrate_bps(bitrate)
            .max_frame_rate(fps as f32)
            // Custom rate control may skip predicted frames. Preserve legacy preset behaviour.
            .enable_skip_frame(rate_limited);
        let enc = Encoder::with_api_config(OpenH264API::from_source(), cfg)
            .map_err(|e| format!("创建编码器失败：{e}"))?;
        Ok(Self {
            enc,
            w,
            h,
            quality,
            fps,
            bitrate,
            rgb: vec![0u8; w * h * 3],
            yuv: openh264::formats::YUVBuffer::new(w, h),
            configured_quality: false,
        })
    }

    /// 送一帧进去，返回 Annex-B 码流（含 SPS/PPS，关键帧时）
    fn push(&mut self, rgba: &[u8], sw: usize, sh: usize, keyframe: bool) -> Result<Vec<u8>, String> {
        use openh264::formats::RgbSliceU8;

        // Common even-sized frames only need a linear packing pass. Replicate the
        // last pixel or row only when chroma sampling requires padding.
        for (row, dst) in self.rgb.chunks_exact_mut(self.w * 3).enumerate() {
            let offset = row.min(sh - 1) * sw * 4;
            let src = &rgba[offset..offset + sw * 4];
            for (rgb, pixel) in dst.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
                rgb.copy_from_slice(&pixel[..3]);
            }
            if sw != self.w {
                dst[sw * 3..].copy_from_slice(&src[(sw - 1) * 4..(sw - 1) * 4 + 3]);
            }
        }

        let src = RgbSliceU8::new(&self.rgb, (self.w, self.h));
        self.yuv.read_rgb8(src);
        if keyframe {
            self.enc.force_intra_frame();
        }
        let bs = self.enc.encode(&self.yuv).map_err(|e| format!("编码失败：{e}"))?;
        let bytes = bs.to_vec();
        // OpenH264 initializes its encoder lazily on the first frame. Preserve all
        // negotiated limits while changing its search complexity for subsequent frames.
        if !self.configured_quality {
            use openh264_sys2::{SEncParamExt, ENCODER_OPTION_SVC_ENCODE_PARAM_EXT};
            let mut params = SEncParamExt::default();
            let api = unsafe { self.enc.raw_api() };
            let read = unsafe { api.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&mut params as *mut SEncParamExt).cast()) };
            let complexity = self.quality.min(2) as _;
            if read != 0 {
                crate::app::log_line("无法读取 H.264 编码参数，沿用编码器默认质量");
            } else if params.iComplexityMode != complexity {
                params.iComplexityMode = complexity;
                if unsafe { api.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&mut params as *mut SEncParamExt).cast()) } != 0 {
                    crate::app::log_line("无法调整 H.264 编码质量，沿用当前编码参数");
                }
            }
            self.configured_quality = true;
        }
        Ok(bytes)
    }
}

/// 整行相等时走切片快速比较；仅透明度变化不会影响 JPEG。
fn block_differs(a: &[u8], b: &[u8], stride: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    (y0..y1).any(|y| {
        let start = (y as usize * stride as usize + x0 as usize) * 4;
        let end = start + (x1 - x0) as usize * 4;
        let (old, new) = (&a[start..end], &b[start..end]);
        old != new && old.chunks_exact(4).zip(new.chunks_exact(4)).any(|(p, q)| p[..3] != q[..3])
    })
}

/* ==========================================================================
   JPEG 编码
   ========================================================================== */

/// 按画质档位给量化表打折扣：数值越大压缩越狠
fn quality_scale(q: u8) -> f32 {
    match q {
        0 => 0.55, // 流畅
        2 => 0.18, // 清晰
        _ => 0.35, // 均衡
    }
}

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

const LUMA_Q: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

const CHROMA_Q: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// 标准 Huffman 表（JPEG 附件 K）
const DC_LUMA_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const DC_LUMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const DC_CHROMA_BITS: [u8; 16] = [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
const DC_CHROMA_VALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const AC_LUMA_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_LUMA_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
    0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
    0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
    0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];
const AC_CHROMA_BITS: [u8; 16] = [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77];
const AC_CHROMA_VALS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
    0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
    0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
    0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
    0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
    0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
    0xf9, 0xfa,
];

/// 生成一张 Huffman 码表：(code, len)
fn build_huff(bits: &[u8; 16], vals: &[u8]) -> Vec<(u16, u8)> {
    let mut table = vec![(0u16, 0u8); 256];
    let mut code = 0u16;
    let mut k = 0usize;
    for (i, &n) in bits.iter().enumerate() {
        for _ in 0..n {
            if k < vals.len() {
                table[vals[k] as usize] = (code, (i + 1) as u8);
                k += 1;
            }
            code += 1;
        }
        code <<= 1;
    }
    table
}

/// 量化表转成实际数值
fn scale_table(base: &[u8; 64], scale: f32) -> [u16; 64] {
    let mut out = [0u16; 64];
    for i in 0..64 {
        let v = base[i] as f32 * scale;
        out[i] = (v.round() as u16).clamp(1, 255);
    }
    out
}

struct BitWriter {
    out: Vec<u8>,
    cur: u32,
    n: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self { out: Vec::with_capacity(64 * 1024), cur: 0, n: 0 }
    }

    fn put(&mut self, bits: u16, len: u8) {
        for i in (0..len).rev() {
            let b = ((bits >> i) & 1) as u8;
            self.cur = (self.cur << 1) | b as u32;
            self.n += 1;
            if self.n == 8 {
                let byte = (self.cur & 0xFF) as u8;
                self.out.push(byte);
                // 0xFF 后面必须补 0x00，否则会被当成标记
                if byte == 0xFF {
                    self.out.push(0x00);
                }
                self.cur = 0;
                self.n = 0;
            }
        }
    }

    /// 补齐到字节边界，0xFF 也补 0x00
    fn flush(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n;
            for _ in 0..pad {
                self.cur = (self.cur << 1) | 1;
            }
            let byte = (self.cur & 0xFF) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0x00);
            }
            self.cur = 0;
            self.n = 0;
        }
    }
}

fn write_marker(out: &mut Vec<u8>, marker: u8) {
    out.push(0xFF);
    out.push(marker);
}

fn write_u16(out: &mut Vec<u8>, v: u16) {
    out.push((v >> 8) as u8);
    out.push((v & 0xFF) as u8);
}

/// DCT 用的 cos 表。编译期算不出来，运行时生成一次
static COS_TABLE: std::sync::OnceLock<[[f32; 8]; 8]> = std::sync::OnceLock::new();

fn cos_table() -> &'static [[f32; 8]; 8] {
    COS_TABLE.get_or_init(|| {
        let mut t = [[0.0f32; 8]; 8];
        for (k, row) in t.iter_mut().enumerate() {
            for (n, cell) in row.iter_mut().enumerate() {
                *cell = (((2 * n + 1) as f32) * k as f32 * std::f32::consts::PI / 16.0).cos();
            }
        }
        t
    })
}

/// 8×8 块的 2D DCT，结果放回原位（前向变换，不缩放）
fn fdct(block: &mut [f32; 64]) {
    if block[1..].iter().all(|v| *v == block[0]) {
        let dc = block[0] * 8.0;
        block.fill(0.0);
        block[0] = dc;
        return;
    }
    let ct = cos_table();
    let mut tmp = [0f32; 64];

    // 行变换
    for y in 0..8 {
        let row = &block[y * 8..y * 8 + 8];
        for k in 0..8 {
            let mut s = 0f32;
            for n in 0..8 {
                s += row[n] * ct[k][n];
            }
            let scale = if k == 0 { 0.353_553_38 } else { 0.5 };
            tmp[y * 8 + k] = s * scale;
        }
    }
    // 列变换
    for x in 0..8 {
        for k in 0..8 {
            let mut s = 0f32;
            for n in 0..8 {
                s += tmp[n * 8 + x] * ct[k][n];
            }
            let scale = if k == 0 { 0.353_553_38 } else { 0.5 };
            block[k * 8 + x] = s * scale;
        }
    }
}

/// 把 RGBA 的一个矩形编码成 JPEG
pub fn encode_jpeg(f: &RawFrame, rx: u32, ry: u32, rw: u32, rh: u32, quality: u8) -> Vec<u8> {
    let scale = quality_scale(quality);
    let lq = scale_table(&LUMA_Q, scale);
    let cq = scale_table(&CHROMA_Q, scale);

    let dc_l = build_huff(&DC_LUMA_BITS, &DC_LUMA_VALS);
    let ac_l = build_huff(&AC_LUMA_BITS, &AC_LUMA_VALS);
    let dc_c = build_huff(&DC_CHROMA_BITS, &DC_CHROMA_VALS);
    let ac_c = build_huff(&AC_CHROMA_BITS, &AC_CHROMA_VALS);

    let mut out = Vec::with_capacity(32 * 1024);

    // ---- SOI + APP0(JFIF) ----
    write_marker(&mut out, 0xD8);
    write_marker(&mut out, 0xE0);
    write_u16(&mut out, 16);
    out.extend_from_slice(b"JFIF\0");
    out.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);

    // ---- DQT ----
    for (id, table) in [(0u8, &lq), (1u8, &cq)] {
        write_marker(&mut out, 0xDB);
        write_u16(&mut out, 2 + 1 + 64);
        out.push(id);
        for i in 0..64 {
            out.push(table[ZIGZAG[i]] as u8);
        }
    }

    // ---- SOF0 ----
    write_marker(&mut out, 0xC0);
    write_u16(&mut out, 8 + 3 * 3);
    out.push(8);
    write_u16(&mut out, rh.max(1) as u16);
    write_u16(&mut out, rw.max(1) as u16);
    out.push(3);
    // 清晰档保留单像素彩色文字的色度；其余档按 2×2 面积平均色度。
    let sampling = if quality == 2 { 1 } else { 2 };
    out.extend_from_slice(&[1, (sampling * 0x11) as u8, 0, 2, 0x11, 1, 3, 0x11, 1]);

    // ---- DHT ----
    for (class, id, bits, vals) in [
        (0u8, 0u8, &DC_LUMA_BITS, &DC_LUMA_VALS[..]),
        (1u8, 0u8, &AC_LUMA_BITS, &AC_LUMA_VALS[..]),
        (0u8, 1u8, &DC_CHROMA_BITS, &DC_CHROMA_VALS[..]),
        (1u8, 1u8, &AC_CHROMA_BITS, &AC_CHROMA_VALS[..]),
    ] {
        write_marker(&mut out, 0xC4);
        write_u16(&mut out, (2 + 1 + 16 + vals.len()) as u16);
        out.push((class << 4) | id);
        out.extend_from_slice(bits);
        out.extend_from_slice(vals);
    }

    // ---- SOS ----
    write_marker(&mut out, 0xDA);
    write_u16(&mut out, 12);
    out.push(3);
    out.extend_from_slice(&[1, 0x00, 2, 0x11, 3, 0x11]);
    out.extend_from_slice(&[0, 63, 0]);

    // ---- 扫描数据 ----
    let mut bits = BitWriter::new();
    let mut pred = [0i32; 3];

    let mcu = 8 * sampling;
    for my in 0..rh.div_ceil(mcu) {
        for mx in 0..rw.div_ceil(mcu) {
            let mut cb = [0f32; 64];
            let mut cr = [0f32; 64];
            for by in 0..sampling {
                for bx in 0..sampling {
                    let mut luma = [0f32; 64];
                    for y in 0..8 {
                        for x in 0..8 {
                            let (dx, dy) = (bx * 8 + x, by * 8 + y);
                            let sx = rx + (mx * mcu + dx).min(rw - 1);
                            let sy = ry + (my * mcu + dy).min(rh - 1);
                            let i = (sy as usize * f.width as usize + sx as usize) * 4;
                            let r = f.pixels[i] as f32;
                            let g = f.pixels[i + 1] as f32;
                            let b = f.pixels[i + 2] as f32;
                            luma[(y * 8 + x) as usize] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                            let ci = (dy / sampling * 8 + dx / sampling) as usize;
                            cb[ci] += -0.168736 * r - 0.331264 * g + 0.5 * b;
                            cr[ci] += 0.5 * r - 0.418688 * g - 0.081312 * b;
                        }
                    }
                    encode_block(&mut luma, &lq, &dc_l, &ac_l, &mut pred[0], &mut bits);
                }
            }
            for (plane, predictor) in [&mut cb, &mut cr].into_iter().zip(&mut pred[1..]) {
                for value in plane.iter_mut() { *value /= (sampling * sampling) as f32; }
                encode_block(plane, &cq, &dc_c, &ac_c, predictor, &mut bits);
            }
        }
    }
    bits.flush();
    out.extend_from_slice(&bits.out);
    write_marker(&mut out, 0xD9);
    out
}

fn encode_block(
    block: &mut [f32; 64],
    q: &[u16; 64],
    dc_tbl: &[(u16, u8)],
    ac_tbl: &[(u16, u8)],
    pred: &mut i32,
    bits: &mut BitWriter,
) {
    fdct(block);

    // 量化 + 之字形重排
    let mut zz = [0i32; 64];
    for i in 0..64 {
        let v = block[i] / q[i] as f32;
        zz[i] = v.round() as i32;
    }

    // DC：差分编码
    let dc = zz[0];
    let diff = dc - *pred;
    *pred = dc;
    let (n, v) = magnitude(diff);
    let (code, len) = dc_tbl[n as usize];
    bits.put(code, len);
    if n > 0 {
        bits.put(v, n);
    }

    // AC：游程 + 值
    let mut run = 0usize;
    for k in 1..64 {
        let val = zz[ZIGZAG[k]];
        if val == 0 {
            run += 1;
            continue;
        }
        while run > 15 {
            // ZRL
            let (c, l) = ac_tbl[0xF0];
            bits.put(c, l);
            run -= 16;
        }
        let (n, v) = magnitude(val);
        let sym = ((run as u8) << 4) | n as u8;
        let (c, l) = ac_tbl[sym as usize];
        bits.put(c, l);
        bits.put(v, n);
        run = 0;
    }
    if run > 0 {
        // EOB
        let (c, l) = ac_tbl[0x00];
        bits.put(c, l);
    }
}

/// 返回 (需要的位数, 该位数的补码形式)
fn magnitude(v: i32) -> (u8, u16) {
    let a = v.unsigned_abs();
    let mut n = 0u8;
    let mut t = a;
    while t > 0 {
        n += 1;
        t >>= 1;
    }
    if v < 0 {
        // 负数用 v-1 + (1<<n) 的一补数形式
        (n, ((1i32 << n) - 1 + v) as u16)
    } else {
        (n, v as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> RawFrame {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                px.push((x * 255 / w.max(1)) as u8);
                px.push((y * 255 / h.max(1)) as u8);
                px.push(128);
                px.push(255);
            }
        }
        RawFrame { width: w, height: h, pixels: px }
    }

    #[test]
    fn fine_lines_survive_three_to_one_reduction() {
        let mut f = gradient(60, 30);
        for (i, px) in f.pixels.chunks_exact_mut(4).enumerate() {
            let level = if i % 3 == 1 { 255 } else { 0 };
            px.copy_from_slice(&[level, level, level, 255]);
        }
        let scaled = downscale_rgba(f, 20);
        assert!(scaled.pixels.chunks_exact(4).all(|p| p == [85, 85, 85, 255]));
    }

    #[test]
    fn all_chroma_quadrants_and_single_pixel_color_edges_survive() {
        for quality in [0, 1, 2] {
            let mut f = gradient(16, 16);
            for (i, px) in f.pixels.chunks_exact_mut(4).enumerate() {
                let (x, y) = (i % 16, i / 16);
                let alternate = if quality == 2 { x % 2 != 0 } else { (x >= 8) != (y >= 8) };
                px.copy_from_slice(if alternate { &[20, 20, 200, 255] } else { &[200, 20, 20, 255] });
            }
            let jpeg = encode_jpeg(&f, 0, 0, 16, 16, quality);
            let image = crate::net::jpegdec::decode(&jpeg).unwrap();
            let worst = f.pixels.iter().zip(image.pixels).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            eprintln!("JPEG preset {quality}: max channel error {worst}");
            let tolerance = if quality == 0 { 32 } else { 18 };
            assert!(worst <= tolerance, "quality {quality}, worst channel error {worst}");
        }
    }

    #[test]
    fn moving_small_marks_repaint_old_and_new_positions() {
        let (w, h) = (97, 35);
        let mut enc = Encoder::with_codec(CODEC_JPEG, 2);
        let mut canvas = vec![0; (w * h * 4) as usize];
        for x in [5, 53, 96] {
            let mut f = gradient(w, h);
            let i = ((3 * w + x) * 4) as usize;
            f.pixels[i..i + 4].copy_from_slice(&[255; 4]);
            let whole = crate::net::jpegdec::decode(&encode_jpeg(&f, 0, 0, w, h, 2)).unwrap();
            for part in enc.encode(f, false) {
                let tile = crate::net::jpegdec::decode(&part.data).unwrap();
                for (y, row) in tile.pixels.chunks_exact(part.w as usize * 4).enumerate() {
                    let start = ((part.y as usize + y) * w as usize + part.x as usize) * 4;
                    canvas[start..start + row.len()].copy_from_slice(row);
                }
            }
            assert_eq!(canvas, whole.pixels, "cursor x={x}");
        }
    }

    #[test]
    fn single_level_changes_are_dirty() {
        let mut f = gradient(32, 32);
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        enc.encode(gradient(32, 32), true);
        f.pixels[(3 * 32 + 4) * 4] += 1;
        assert_eq!(enc.encode(f, false).len(), 1);
    }

    #[test]
    fn jpeg_roundtrip_close_enough() {
        let f = gradient(160, 96);
        let data = encode_jpeg(&f, 0, 0, f.width, f.height, 1);
        // SOI / EOI
        assert_eq!(&data[..2], &[0xFF, 0xD8]);
        assert_eq!(&data[data.len() - 2..], &[0xFF, 0xD9]);

        let img = crate::net::jpegdec::decode(&data).expect("解码失败");
        assert_eq!(img.width, 160);
        assert_eq!(img.height, 96);

        // 渐变图经过 4:2:0 + 量化，允许有损，但平均误差要小
        let mut err = 0i64;
        for i in 0..(160 * 96) as usize {
            for c in 0..3 {
                let a = f.pixels[i * 4 + c] as i64;
                let b = img.pixels[i * 4 + c] as i64;
                err += (a - b).abs();
            }
        }
        let mean = err as f64 / (160 * 96 * 3) as f64;
        assert!(mean < 6.0, "平均误差过大：{mean:.2}");
    }

    #[test]
    fn static_frame_is_not_sent() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        let f = gradient(64, 64);
        assert_eq!(enc.encode(f, true).len(), 1, "关键帧必须发");
        let f2 = gradient(64, 64);
        assert!(enc.encode(f2, false).is_empty(), "完全相同的帧不该发包");
    }

    #[test]
    fn small_change_uses_partial_rect() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        let f = gradient(320, 240);
        assert_eq!(enc.encode(f, true).len(), 1);

        let mut f2 = gradient(320, 240);
        // 只在左上角改一小块
        for y in 8..24 {
            for x in 8..24 {
                let i = ((y * 320 + x) * 4) as usize;
                f2.pixels[i] = 0;
                f2.pixels[i + 1] = 0;
                f2.pixels[i + 2] = 0;
            }
        }
        let parts = enc.encode(f2, false);
        assert_eq!(parts.len(), 1, "只有一块变化，不该切多块");
        let vf = &parts[0];
        assert!(!vf.key, "局部变化不该发关键帧");
        assert!(vf.w < 320, "差分区域应该小于整屏，实际 {}", vf.w);
        assert!(vf.x + vf.w <= 320 && vf.y + vf.h <= 240, "区域越界");
    }

    /// 两处相距很远的小变化，必须切成两块，而不是合成一个覆盖整屏的外接矩形。
    ///
    /// 这就是这次改动的核心：旧实现取所有变化块的外接矩形，
    /// 左上角动一下 + 右下角动一下 = 整屏重发，码率瞬间翻几十倍。
    #[test]
    fn two_far_apart_changes_become_two_rects() {
        let (w, h) = (640u32, 480u32);
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        let f = gradient(w, h);
        assert_eq!(enc.encode(f, true).len(), 1);

        let mut f2 = gradient(w, h);
        let mut poke = |fx: u32, fy: u32, fx2: u32, fy2: u32| {
            for y in fy..fy + 16 {
                for x in fx..fx2 {
                    let i = ((y * w + x) * 4) as usize;
                    f2.pixels[i] = 0;
                    f2.pixels[i + 1] = 0;
                    f2.pixels[i + 2] = 0;
                }
            }
            let _ = fy2;
        };
        poke(16, 16, 32, 32); // 左上
        poke(560, 400, 576, 416); // 右下

        // 临时测量：旧的"外接矩形"一次要发多少字节
        let bbox_w = 576 - 16;
        let bbox_h = 416 - 16;
        let old_bytes = encode_jpeg(&f2, 16, 16, bbox_w, bbox_h, 1).len();
        let parts = enc.encode(f2, false);
        assert_eq!(parts.len(), 2, "两处独立变化应切成两块，实际 {}", parts.len());
        // 流量是这次改动的目的，用字节数把它钉死。
        // 实测这张渐变测试图上：外接矩形 9441 字节 / 多矩形 1262 字节（省 86.6%）。
        let new_bytes: usize = parts.iter().map(|p| p.data.len()).sum();
        assert!(
            new_bytes * 2 < old_bytes,
            "多矩形应至少省一半流量：新 {new_bytes} 字节 vs 旧外接矩形 {old_bytes} 字节"
        );

        // 两块加起来必须远小于整屏——旧的"外接矩形"会等于整屏
        let area: u64 = parts.iter().map(|p| p.w as u64 * p.h as u64).sum();
        let full = (w * h) as u64;
        assert!(
            area * 4 < full,
            "两块总面积 {area} 不该接近整屏 {full}（说明还在用外接矩形）"
        );
        for p in &parts {
            assert!(!p.key);
            assert!(p.x + p.w <= w && p.y + p.h <= h, "区域越界");
        }
    }

    /// 变化铺满整屏时只发一帧，不要切成几十块
    #[test]
    fn full_screen_change_collapses_to_one_rect() {
        let (w, h) = (320u32, 240u32);
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        enc.encode(gradient(w, h), true);

        let mut f2 = gradient(w, h);
        for px in f2.pixels.chunks_exact_mut(4) {
            px[0] = 255 - px[0];
            px[1] = 255 - px[1];
            px[2] = 255 - px[2];
        }
        let parts = enc.encode(f2, false);
        assert_eq!(parts.len(), 1, "整屏变化应合并成一帧");
        assert_eq!((parts[0].x, parts[0].y, parts[0].w, parts[0].h), (0, 0, w, h));
    }

    /// 序号必须单调递增，主控端靠它判断丢帧
    #[test]
    fn frame_seq_is_monotonic() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        let mut last = 0u32;
        for i in 0..5 {
            let mut f = gradient(64, 64);
            if i > 0 {
                f.pixels[0] = (i * 40) as u8;
            }
            for vf in enc.encode(f, i == 0) {
                assert!(vf.seq > last, "seq 必须递增：{} -> {}", last, vf.seq);
                last = vf.seq;
            }
        }
    }
}

#[cfg(test)]
mod h264_tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> RawFrame {
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                px.push((x * 255 / w.max(1)) as u8);
                px.push((y * 255 / h.max(1)) as u8);
                px.push(128);
                px.push(255);
            }
        }
        RawFrame { width: w, height: h, pixels: px }
    }

    #[test]
    fn custom_h264_target_changes_encoded_bytes() {
        let mut sizes = Vec::new();
        for kbps in [500, 8000] {
            let mut enc = Encoder::with_codec(CODEC_H264, 2);
            enc.custom = Some((1920, kbps));
            let mut bytes = 0;
            for n in 0..30u32 {
                let mut f = gradient(640, 360);
                for (i, px) in f.pixels.chunks_exact_mut(4).enumerate() {
                    let x = i as u32 % 640 + n * 5;
                    let y = i as u32 / 640;
                    let texture = x.wrapping_mul(1234567) ^ y.wrapping_mul(54321) ^ (x * y);
                    px[0] ^= (texture >> 8) as u8;
                    px[1] ^= (texture >> 12) as u8;
                }
                bytes += enc.encode(f, n == 0).iter().map(|p| p.data.len()).sum::<usize>();
            }
            sizes.push(bytes);
        }
        eprintln!("30 H264 frames at 500 / 8000 kbps: {sizes:?} bytes");
        assert!(sizes[1] > sizes[0] * 2);
    }

    #[test]
    #[ignore = "large release-mode codec integration test"]
    fn custom_uhd_codec_roundtrip() {
        let mut enc = Encoder::with_codec(CODEC_H264, 2);
        let mut dec = crate::net::videodec::Decoder::new(CODEC_H264);
        for (w, h, kbps) in [(3840, 2160, 20000), (7680, 4320, 50000), (3840, 2160, 8000)] {
            enc.custom = Some((w as u16, kbps));
            let start = std::time::Instant::now();
            let frames = enc.encode(gradient(w, h), true);
            let encoded = start.elapsed();
            let mut pixels = 0;
            let mut bytes = 0;
            let (mut x, mut y) = (0, 0);
            for (i, f) in frames.iter().enumerate() {
                assert_eq!((f.x, f.y, f.screen_w, f.screen_h), (x, y, w, h));
                assert_eq!(f.key, i == 0);
                assert_eq!(f.data.starts_with(&[0xff, 0xd8]), w == 7680);
                assert!(f.data.len() + 128 < qzoj_proto::MAX_FRAME_LEN);
                let img = dec.decode(&f.data).unwrap().unwrap();
                assert_eq!((img.width, img.height), (f.w, f.h));
                let (cx, cy) = (f.w / 2, f.h / 2);
                let idx = ((cy * f.w + cx) * 4) as usize;
                assert!(img.pixels[idx].abs_diff(((cx + x) * 255 / w) as u8) < 10);
                assert!(img.pixels[idx+1].abs_diff(((cy + y) * 255 / h) as u8) < 10);
                pixels += f.w * f.h;
                bytes += f.data.len();
                x += f.w;
                if x == w { x = 0; y += f.h; }
            }
            assert_eq!(pixels, w * h);
            assert_eq!((x, y), (0, h));
            eprintln!("{w}x{h} {kbps} kbps: {} packets, {bytes} bytes, encode {:?}, roundtrip {:?}", frames.len(), encoded, start.elapsed());
        }
    }

    /// H.264 编解码闭环：解出来的尺寸要对，画面不能是纯色
    #[test]
    fn h264_roundtrip() {
        let (w, h) = (320u32, 240u32);
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        let frames = enc.encode(gradient(w, h), true);
        assert_eq!(frames.len(), 1, "关键帧必须发出去");
        assert!(frames[0].key, "首帧必须是关键帧，否则解码器拿不到 SPS/PPS");
        assert_eq!((frames[0].w, frames[0].h), (w, h));

        let mut dec = crate::net::videodec::Decoder::new(CODEC_H264);
        let img = dec.decode(&frames[0].data).expect("解码不应报错").expect("应解出一帧");
        assert_eq!((img.width, img.height), (w, h));

        // 渐变图不可能是单一颜色，抽几个点确认不是黑屏
        let px = &img.pixels;
        let distinct = (0..(w * h) as usize)
            .step_by(997)
            .map(|i| (px[i * 4], px[i * 4 + 1], px[i * 4 + 2]))
            .collect::<std::collections::HashSet<_>>();
        assert!(distinct.len() > 8, "解出来的画面像纯色，可能解码失败：{} 种颜色", distinct.len());
    }

    #[test]
    fn h264_preserves_black_white_and_primary_colors() {
        let palette = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 255, 0], [0, 0, 255]];
        let mut f = gradient(160, 32);
        for (i, px) in f.pixels.chunks_exact_mut(4).enumerate() {
            px[..3].copy_from_slice(&palette[i % 160 / 32]);
        }
        let encoded = Encoder::with_codec(CODEC_H264, 2).encode(f, true);
        let img = crate::net::videodec::Decoder::new(CODEC_H264).decode(&encoded[0].data).unwrap().unwrap();
        for (bar, expected) in palette.iter().enumerate() {
            let i = (160 * 16 + bar * 32 + 16) * 4;
            for c in 0..3 {
                assert!(expected[c].abs_diff(img.pixels[i + c]) <= 8, "bar {bar}: {:?}", &img.pixels[i..i+3]);
            }
        }
    }

    /// 完全没变的帧不该产生流量（H.264 下靠内存比对，不靠 P 帧）
    #[test]
    fn h264_static_frame_not_sent() {
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        assert_eq!(enc.encode(gradient(320, 240), true).len(), 1);
        assert!(enc.encode(gradient(320, 240), false).is_empty(), "没变化不该发");
    }

    #[test]
    fn h264_pref_changes_send_decodable_keyframes_on_static_screen() {
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        for (quality, fps) in [(1, 30), (1, 60), (2, 60)] {
            enc.quality = quality;
            enc.fps = fps;
            let frames = enc.encode(gradient(640, 480), false);
            assert_eq!(frames.len(), 1);
            assert!(frames[0].key);
            let mut dec = crate::net::videodec::Decoder::new(CODEC_H264);
            assert!(dec.decode(&frames[0].data).unwrap().is_some());
            assert!(enc.encode(gradient(640, 480), false).is_empty());
        }
    }

    /// 奇数尺寸的屏幕：补齐到偶数后仍要能编能解，不能崩
    #[test]
    fn h264_odd_dimensions_are_padded() {
        let (w, h) = (641u32, 361u32);
        let mut enc = Encoder::with_codec(CODEC_H264, 2);
        let frames = enc.encode(gradient(w, h), true);
        assert_eq!(frames.len(), 1);

        let mut dec = crate::net::videodec::Decoder::new(CODEC_H264);
        let img = dec.decode(&frames[0].data).unwrap().unwrap();
        // 解码尺寸是补齐后的偶数，主控端按 641x361 裁剪显示
        assert_eq!((img.width, img.height), (642, 362));
        assert_eq!(img.pixels.len(), (642 * 362 * 4) as usize);
    }

    /// 连续帧（P 帧）也要能一路解下来
    #[test]
    fn h264_inter_frames_decode() {
        let (w, h) = (320u32, 240u32);
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        let mut dec = crate::net::videodec::Decoder::new(CODEC_H264);

        let mut decoded = 0;
        for i in 0..4u32 {
            let mut f = gradient(w, h);
            // 每帧挪一小块，制造帧间差异
            for y in 10..40 {
                for x in (10 + i * 20)..(30 + i * 20) {
                    let idx = ((y * w + x) * 4) as usize;
                    f.pixels[idx] = 255;
                    f.pixels[idx + 1] = 0;
                    f.pixels[idx + 2] = 0;
                }
            }
            for vf in enc.encode(f, i == 0) {
                if let Some(img) = dec.decode(&vf.data).unwrap() {
                    assert_eq!((img.width, img.height), (w, h));
                    decoded += 1;
                }
            }
        }
        assert_eq!(decoded, 4, "四帧都应解出来，实际 {decoded}");
    }

    /// 协商到 H.264 时，码流应当是真 H.264（以 Annex-B 起始码 00 00 00 01 开头）
    #[test]
    fn h264_bitstream_has_start_code() {
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        let frames = enc.encode(gradient(320, 240), true);
        let d = &frames[0].data;
        assert!(d.len() > 4);
        assert_eq!(&d[..4], &[0, 0, 0, 1], "Annex-B 起始码不对");
    }

    /// 首帧的**切片** NAL 必须是 IDR（type 5），否则解码器没有参考帧，后面一串 P 帧全废。
    /// 注意 SPS(7)/PPS(8) 会排在前面，要跳过它们。
    #[test]
    fn h264_first_frame_is_real_idr() {
        let mut enc = Encoder::with_codec(CODEC_H264, 1);
        let frames = enc.encode(gradient(320, 240), true);
        assert_eq!(frames.len(), 1);
        let d = &frames[0].data;

        let mut types = Vec::new();
        let mut i = 0usize;
        while i + 4 < d.len() {
            let start =
                if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 0 && d[i + 3] == 1 { Some(4) }
                else if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 { Some(3) }
                else { None };
            if let Some(n) = start {
                types.push(d[i + n] & 0x1F);
                i += n;
            } else {
                i += 1;
            }
        }
        assert!(!types.is_empty(), "没找到任何 NAL");
        // 必须有参数集，否则解码器起不来
        assert!(types.contains(&7) && types.contains(&8), "缺 SPS/PPS：{types:?}");
        // 第一个切片必须是 IDR
        let first_slice = types.iter().find(|&&t| t == 1 || t == 5).copied();
        assert_eq!(first_slice, Some(5), "首帧第一个切片 NAL 是 {first_slice:?}，不是 IDR(5)；NAL 序列 {types:?}");
    }
}

#[cfg(test)]
mod downscale_tests {
    use super::*;

    fn frame(w: u32, h: u32) -> RawFrame {
        let mut p = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                p.push((x * 255 / w.max(1)) as u8);
                p.push((y * 255 / h.max(1)) as u8);
                p.push(128);
                p.push(255);
            }
        }
        RawFrame { width: w, height: h, pixels: p }
    }

    #[test]
    fn smooth_preset_really_outputs_720p() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 0);
        let frames = enc.encode(frame(1920, 1080), true);
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0].screen_w, frames[0].screen_h), (1280, 720));
    }

    #[test]
    fn balanced_preset_caps_at_1080p() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 1);
        let frames = enc.encode(frame(2560, 1440), true);
        assert_eq!((frames[0].screen_w, frames[0].screen_h), (1920, 1080));
    }

    #[test]
    fn sharp_preset_keeps_original_resolution() {
        let mut enc = Encoder::with_codec(CODEC_JPEG, 2);
        let frames = enc.encode(frame(2560, 1440), true);
        assert_eq!((frames[0].screen_w, frames[0].screen_h), (2560, 1440));
    }

    #[test]
    fn downscale_keeps_even_dimensions_and_opaque_alpha() {
        let f = downscale_rgba(frame(1919, 1079), 1280);
        assert_eq!(f.width % 2, 0);
        assert_eq!(f.height % 2, 0);
        assert!(f.pixels.chunks_exact(4).all(|p| p[3] == 255));
    }
}
