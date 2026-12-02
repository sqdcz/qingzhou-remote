//! 编码：找变化区域 -> JPEG 压缩。
//!
//! 屏幕内容绝大部分时间是静止的，整屏 JPEG 每帧发一遍是纯浪费。
//! 这里做最简单的**脏矩形**：
//!
//! 1. 把新帧和上一帧按 16×16 的块比较，标出有变化的块
//! 2. 把这些块合成一个外接矩形（不切分多个区域，省协议复杂度）
//! 3. 只对这个矩形做 JPEG，贴回主控端的画布上
//!
//! 外接矩形在"两头各动一下"时会退化成整屏，所以再加一条兜底策略：
//! 变化面积超过 55% 就直接发整屏关键帧，省得算。
//!
//! JPEG 自己手写（标准库 + 无依赖）：屏幕内容是有大块纯色的合成图，
//! 4:2:0 色度下采样 + 标准量化表 α 调到 0.35，1080p 整屏约 60–120 KB，
//! 肉眼看不出差别。

use qzoj_proto::VideoFrame;

use crate::platform::RawFrame;

/// 16 像素一格，太小了判断次数多，太大了漏画
const BLOCK: u32 = 16;
/// 变化面积超过整屏这个比例就直接发全帧
const FULL_FRAME_RATIO: f32 = 0.55;

pub struct Encoder {
    /// 上一帧 RGBA，用来做差分
    prev: Option<RawFrame>,
    seq: u32,
    /// 画质 0=流畅 1=均衡 2=清晰
    pub quality: u8,
}

impl Encoder {
    pub fn new(quality: u8) -> Self {
        Self { prev: None, seq: 0, quality }
    }

    /// 尺寸变了就扔掉参考帧，下次一定发关键帧
    pub fn reset(&mut self) {
        self.prev = None;
    }

    /// 编码一帧。返回 `None` 表示这一帧和上一帧完全没有变化，不用发。
    pub fn encode(&mut self, frame: RawFrame, force_key: bool) -> Option<VideoFrame> {
        let (sw, sh) = (frame.width, frame.height);
        let key = force_key || self.prev.is_none();

        let region = if key {
            (0, 0, sw, sh)
        } else {
            let prev = self.prev.as_ref()?;
            if prev.width != sw || prev.height != sh {
                // 尺寸变化：整屏重发
                return self.finish(frame, 0, 0, sw, sh, true);
            }
            match dirty_rect(&prev.pixels, &frame.pixels, sw, sh) {
                None => {
                    // 完全没动：只更新参考帧，不产生流量
                    self.prev = Some(frame);
                    return None;
                }
                Some(r) => r,
            }
        };

        let (x, y, w, h) = region;
        self.finish(frame, x, y, w, h, key)
    }

    fn finish(&mut self, frame: RawFrame, x: u32, y: u32, w: u32, h: u32, key: bool) -> Option<VideoFrame> {
        self.seq = self.seq.wrapping_add(1);
        let data = encode_jpeg(&frame, x, y, w, h, self.quality);
        let (sw, sh) = (frame.width, frame.height);
        self.prev = Some(frame);
        Some(VideoFrame {
            seq: self.seq,
            x,
            y,
            w,
            h,
            screen_w: sw,
            screen_h: sh,
            data,
            key,
        })
    }
}

/// 找出变化块的外接矩形；没变化返回 `None`
fn dirty_rect(a: &[u8], b: &[u8], w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;

    let bx = w.div_ceil(BLOCK);
    let by = h.div_ceil(BLOCK);

    for cy in 0..by {
        for cx in 0..bx {
            let x0 = cx * BLOCK;
            let y0 = cy * BLOCK;
            let x1 = (x0 + BLOCK).min(w);
            let y1 = (y0 + BLOCK).min(h);

            if !block_differs(a, b, w, x0, y0, x1, y1) {
                continue;
            }
            any = true;
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
    }

    if !any {
        return None;
    }

    // 变化太散就不值得差分，直接整屏
    let area = (max_x - min_x) * (max_y - min_y);
    if (area as f32) > (w * h) as f32 * FULL_FRAME_RATIO {
        return Some((0, 0, w, h));
    }
    Some((min_x, min_y, max_x - min_x, max_y - min_y))
}

/// 抽点比较：每块只看 4 个像素就够判断"变了没有"
fn block_differs(a: &[u8], b: &[u8], stride: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    let mx = (x0 + x1) / 2;
    let my = (y0 + y1) / 2;
    let pts = [(x0, y0), (x1 - 1, y0), (x0, y1 - 1), (mx, my)];
    for (x, y) in pts {
        let i = ((y * stride + x) * 4) as usize;
        if i + 3 >= a.len() || i + 3 >= b.len() {
            return true;
        }
        // 允许 ±2 的抗锯齿抖动，避免光标闪烁把整屏都标脏
        for c in 0..3 {
            let d = (a[i + c] as i32 - b[i + c] as i32).abs();
            if d > 2 {
                return true;
            }
        }
    }
    false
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
    // Y: 2x2 采样，Cb/Cr 1x1 —— 4:2:0
    out.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);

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

    let mcu_w = rw.div_ceil(16);
    let mcu_h = rh.div_ceil(16);

    // 复用缓冲：一个 MCU 里的 6 个 8×8 块
    let mut blocks = [[0f32; 64]; 6];

    for my in 0..mcu_h {
        for mx in 0..mcu_w {
            // 采样：4 个 Y 块 + 1 个 Cb + 1 个 Cr
            for by in 0..2u32 {
                for bx in 0..2u32 {
                    let bi = (by * 2 + bx) as usize;
                    fill_block(
                        &mut blocks[bi],
                        f,
                        rx + mx * 16 + bx * 8,
                        ry + my * 16 + by * 8,
                        0,
                    );
                }
            }
            fill_block(&mut blocks[4], f, rx + mx * 16, ry + my * 16, 1);
            fill_block(&mut blocks[5], f, rx + mx * 16, ry + my * 16, 2);

            for (i, blk) in blocks.iter_mut().enumerate() {
                let (dc_tbl, ac_tbl, q) = if i < 4 {
                    (&dc_l, &ac_l, &lq)
                } else {
                    (&dc_c, &ac_c, &cq)
                };
                let comp = if i < 4 { 0 } else { i - 3 };
                encode_block(blk, q, dc_tbl, ac_tbl, &mut pred[comp], &mut bits);
            }
        }
    }
    bits.flush();
    out.extend_from_slice(&bits.out);
    write_marker(&mut out, 0xD9);
    out
}

/// 把一个 8×8 区域填进块里。`plane` 0=Y 1=Cb 2=Cr
fn fill_block(out: &mut [f32; 64], f: &RawFrame, x0: u32, y0: u32, plane: usize) {
    let sw = f.width;
    let sh = f.height;
    for y in 0..8u32 {
        for x in 0..8u32 {
            let sx = (x0 + x).min(sw.saturating_sub(1));
            let sy = (y0 + y).min(sh.saturating_sub(1));
            let i = ((sy * sw + sx) * 4) as usize;
            let r = f.pixels[i] as f32;
            let g = f.pixels[i + 1] as f32;
            let b = f.pixels[i + 2] as f32;
            let v = match plane {
                0 => 0.299 * r + 0.587 * g + 0.114 * b,
                1 => -0.168_736 * r - 0.331_264 * g + 0.5 * b + 128.0,
                _ => 0.5 * r - 0.418_688 * g - 0.081_312 * b + 128.0,
            };
            // 超出区域时夹到最近像素，边缘不会出现黑边
            out[(y * 8 + x) as usize] = v - 128.0;
        }
    }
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
        let mut enc = Encoder::new(1);
        let f = gradient(64, 64);
        assert!(enc.encode(f, true).is_some(), "关键帧必须发");
        let f2 = gradient(64, 64);
        assert!(enc.encode(f2, false).is_none(), "完全相同的帧不该发包");
    }

    #[test]
    fn small_change_uses_partial_rect() {
        let mut enc = Encoder::new(1);
        let f = gradient(320, 240);
        enc.encode(f, true).unwrap();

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
        let vf = enc.encode(f2, false).expect("应该检测到变化");
        assert!(!vf.key, "局部变化不该发关键帧");
        assert!(vf.w < 320, "差分区域应该小于整屏，实际 {}", vf.w);
        assert!(vf.x + vf.w <= 320 && vf.y + vf.h <= 240, "区域越界");
    }
}
