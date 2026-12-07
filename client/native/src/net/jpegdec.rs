//! JPEG 解码（基线帧，4:2:0 / 4:4:4 / 灰度）。
//!
//! 手写的原因和编码一样：不引依赖、编译快。解码比编码多两件事——
//! 解析标记段、按 Huffman 表还原系数——实现只有 200 行。

/// 解码出的图像：RGBA8
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct HuffTable {
    /// (code, len) -> value 的查找表：按长度分桶
    max_code: [i32; 17],
    val_ptr: [i32; 17],
    min_code: [i32; 17],
    values: Vec<u8>,
}

impl HuffTable {
    fn new(bits: &[u8; 16], values: Vec<u8>) -> Self {
        let mut max_code = [-1i32; 17];
        let mut val_ptr = [0i32; 17];
        let mut min_code = [0i32; 17];
        let mut code = 0i32;
        let mut k = 0i32;
        for l in 1..=16usize {
            let n = bits[l - 1] as i32;
            if n > 0 {
                val_ptr[l] = k;
                min_code[l] = code;
                code += n;
                k += n;
                max_code[l] = code - 1;
            }
            code <<= 1;
        }
        Self { max_code, val_ptr, min_code, values }
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    n: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, buf: 0, n: 0 }
    }

    fn fill(&mut self) -> bool {
        while self.n <= 24 {
            if self.pos >= self.data.len() {
                return false;
            }
            let mut b = self.data[self.pos];
            self.pos += 1;
            // 字节填充：FF 00 代表真实的 FF
            if b == 0xFF {
                if self.pos < self.data.len() && self.data[self.pos] == 0x00 {
                    self.pos += 1;
                } else {
                    return false;
                }
            }
            self.buf |= (b as u32) << (24 - self.n);
            self.n += 8;
            b = 0;
            let _ = b;
        }
        true
    }

    fn bits(&mut self, want: u8) -> i32 {
        if want == 0 {
            return 0;
        }
        if want > self.n && !self.fill() {
            // 数据不够就补 0，尽力解码，不 panic
        }
        if want > self.n {
            let v = (self.buf >> (32 - self.n)) as i32;
            self.buf <<= self.n;
            self.n = 0;
            return v;
        }
        let v = (self.buf >> (32 - want)) as i32;
        self.buf <<= want;
        self.n -= want;
        v
    }

    fn huff(&mut self, t: &HuffTable) -> i32 {
        let mut code = self.bits(1);
        for l in 1..=16usize {
            if code <= t.max_code[l] {
                let idx = t.val_ptr[l] + (code - t.min_code[l]);
                return *t.values.get(idx as usize).unwrap_or(&0) as i32;
            }
            code = (code << 1) | self.bits(1);
        }
        0
    }
}

fn extend(v: i32, n: u8) -> i32 {
    if n == 0 {
        return 0;
    }
    if v < (1 << (n - 1)) {
        v - (1 << n) + 1
    } else {
        v
    }
}

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

static IDCT_COS: std::sync::OnceLock<[[f32; 8]; 8]> = std::sync::OnceLock::new();

fn idct_table() -> &'static [[f32; 8]; 8] {
    IDCT_COS.get_or_init(|| {
        let mut t = [[0f32; 8]; 8];
        for (x, row) in t.iter_mut().enumerate() {
            for (u, cell) in row.iter_mut().enumerate() {
                let cu = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *cell = cu * 0.5 * (((2 * x + 1) as f32) * u as f32 * std::f32::consts::PI / 16.0).cos();
            }
        }
        t
    })
}

/// 反量化的系数块 -> 8×8 像素（YCbCr 平面值）
fn idct(coef: &[i32; 64], out: &mut [f32; 64]) {
    if coef[1..].iter().all(|&v| v == 0) {
        out.fill(128.0 + coef[0] as f32 * 0.125);
        return;
    }
    let t = idct_table();
    let mut tmp = [0f32; 64];
    // 行（u 方向）
    for v in 0..8 {
        for x in 0..8 {
            let mut s = 0f32;
            for u in 0..8 {
                s += coef[v * 8 + u] as f32 * t[x][u];
            }
            tmp[v * 8 + x] = s;
        }
    }
    // 列（v 方向）
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0f32;
            for v in 0..8 {
                s += tmp[v * 8 + x] * t[y][v];
            }
            out[y * 8 + x] = s + 128.0;
        }
    }
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    dc_tbl: usize,
    ac_tbl: usize,
    pred: i32,
    /// 每 MCU 内的宽度（h*8）与行宽
    stride: usize,
    plane: Vec<f32>,
}

pub fn decode(data: &[u8]) -> Result<Decoded, String> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err("不是 JPEG（缺 SOI）".into());
    }
    let mut pos = 2usize;
    let mut qt = [[1u16; 64]; 4];
    let mut dc_tables: Vec<Option<HuffTable>> = (0..4).map(|_| None).collect();
    let mut ac_tables: Vec<Option<HuffTable>> = (0..4).map(|_| None).collect();
    let mut comps: Vec<Component> = Vec::new();
    let mut width = 0usize;
    let mut height = 0usize;
    let mut hmax = 1usize;
    let mut vmax = 1usize;
    let mut progressive = false;

    // ---- 标记段 ----
    loop {
        if pos + 1 >= data.len() {
            return Err("JPEG 数据不完整（找不到 SOS）".into());
        }
        if data[pos] != 0xFF {
            pos += 1;
            continue;
        }
        let marker = data[pos + 1];
        pos += 2;
        match marker {
            0xD8 | 0x01 => continue,
            0xD9 => break,
            _ => {}
        }
        if pos + 2 > data.len() {
            return Err("段长度缺失".into());
        }
        let len = ((data[pos] as usize) << 8) | data[pos + 1] as usize;
        let seg = data
            .get(pos + 2..pos + len)
            .ok_or_else(|| "段长度越界".to_string())?;

        match marker {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let pq = seg[i] >> 4;
                    let tq = (seg[i] & 0x0F) as usize;
                    i += 1;
                    if tq > 3 {
                        return Err("量化表编号越界".into());
                    }
                    for k in 0..64 {
                        let v = if pq == 0 {
                            let v = seg.get(i).copied().unwrap_or(1) as u16;
                            i += 1;
                            v
                        } else {
                            let v = ((seg.get(i).copied().unwrap_or(0) as u16) << 8)
                                | seg.get(i + 1).copied().unwrap_or(0) as u16;
                            i += 2;
                            v
                        };
                        qt[tq][ZIGZAG[k]] = v.max(1);
                    }
                }
            }
            0xC4 => {
                let mut i = 0;
                while i + 17 <= seg.len() {
                    let class = seg[i] >> 4;
                    let id = (seg[i] & 0x0F) as usize;
                    let mut bits = [0u8; 16];
                    bits.copy_from_slice(&seg[i + 1..i + 17]);
                    let count: usize = bits.iter().map(|&b| b as usize).sum();
                    let vals = seg
                        .get(i + 17..i + 17 + count)
                        .ok_or_else(|| "Huffman 表越界".to_string())?
                        .to_vec();
                    i += 17 + count;
                    if id > 3 {
                        continue;
                    }
                    let t = HuffTable::new(&bits, vals);
                    if class == 0 {
                        dc_tables[id] = Some(t);
                    } else {
                        ac_tables[id] = Some(t);
                    }
                }
            }
            0xC0 | 0xC1 => {
                if seg.len() < 6 {
                    return Err("SOF 段太短".into());
                }
                height = ((seg[1] as usize) << 8) | seg[2] as usize;
                width = ((seg[3] as usize) << 8) | seg[4] as usize;
                if !qzoj_proto::valid_video_size(width as u32, height as u32) {
                    return Err("JPEG 尺寸超出视频上限".into());
                }
                let nc = seg[5] as usize;
                if !comps.is_empty() || !matches!(nc, 1 | 3) { return Err("不支持的 JPEG 分量".into()); }
                for c in 0..nc {
                    let base = 6 + c * 3;
                    if base + 2 >= seg.len() {
                        return Err("SOF 分量越界".into());
                    }
                    let id = seg[base];
                    let hv = seg[base + 1];
                    let h = (hv >> 4) as usize;
                    let v = (hv & 0x0F) as usize;
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) { return Err("JPEG 采样系数越界".into()); }
                    let tq = seg[base + 2] as usize;
                    hmax = hmax.max(h);
                    vmax = vmax.max(v);
                    comps.push(Component {
                        id,
                        h: h.max(1),
                        v: v.max(1),
                        tq: tq.min(3),
                        dc_tbl: 0,
                        ac_tbl: 0,
                        pred: 0,
                        stride: 0,
                        plane: Vec::new(),
                    });
                }
            }
            0xC2 => {
                progressive = true;
            }
            0xDA => {
                if comps.is_empty() {
                    return Err("SOS 出现在 SOF 之前".into());
                }
                let ns = *seg.first().ok_or("SOS 段为空")? as usize;
                if ns > comps.len() || seg.len() < 1 + ns * 2 + 3 { return Err("SOS 分量越界".into()); }
                for i in 0..ns {
                    let cid = seg[1 + i * 2];
                    let tables = seg[2 + i * 2];
                    if let Some(c) = comps.iter_mut().find(|c| c.id == cid) {
                        c.dc_tbl = (tables >> 4) as usize & 3;
                        c.ac_tbl = (tables & 0x0F) as usize & 3;
                    }
                }
                let scan_start = pos + len;
                if progressive {
                    // 渐进式不在支持范围，退回一张灰图，至少不崩
                    return Ok(Decoded {
                        width: width.max(1) as u32,
                        height: height.max(1) as u32,
                        pixels: vec![128; width.max(1) * height.max(1) * 4],
                    });
                }
                return decode_scan(data, scan_start, width, height, hmax, vmax, &qt, &dc_tables, &ac_tables, &comps);
            }
            _ => {}
        }
        pos += len;
    }
    Err("没有找到图像数据".into())
}

#[allow(clippy::too_many_arguments)]
fn decode_scan(
    data: &[u8],
    start: usize,
    width: usize,
    height: usize,
    hmax: usize,
    vmax: usize,
    qt: &[[u16; 64]; 4],
    dc_tables: &[Option<HuffTable>],
    ac_tables: &[Option<HuffTable>],
    comps_in: &[Component],
) -> Result<Decoded, String> {
    if width == 0 || height == 0 {
        return Err("图像尺寸为 0".into());
    }
    let mcu_w = (width + 8 * hmax - 1) / (8 * hmax);
    let mcu_h = (height + 8 * vmax - 1) / (8 * vmax);

    let mut comps: Vec<Component> = comps_in
        .iter()
        .map(|c| Component {
            id: c.id,
            h: c.h,
            v: c.v,
            tq: c.tq,
            dc_tbl: c.dc_tbl,
            ac_tbl: c.ac_tbl,
            pred: 0,
            stride: c.h * 8,
            plane: vec![0f32; c.h * c.v * 64],
        })
        .collect();

    let mut out = vec![0u8; width * height * 4];
    let mut br = BitReader::new(&data[start..]);
    let max_s = 10; // 防止坏数据死循环

    let mut coef: [i32; 64];
    let mut pixels = [0f32; 64];

    for my in 0..mcu_h {
        for mx in 0..mcu_w {
            for ci in 0..comps.len() {
                let (ch, cv) = (comps[ci].h, comps[ci].v);
                for by in 0..cv {
                    for bx in 0..ch {
                        // 每个块都要复位系数
                        coef = [0i32; 64];
                        let dc_t = comps[ci].dc_tbl;
                        let ac_t = comps[ci].ac_tbl;
                        let Some(dc_tbl) = dc_tables.get(dc_t).and_then(|t| t.as_ref()) else {
                            return Err("缺少 DC 表".into());
                        };
                        let Some(ac_tbl) = ac_tables.get(ac_t).and_then(|t| t.as_ref()) else {
                            return Err("缺少 AC 表".into());
                        };

                        let t = br.huff(dc_tbl);
                        let diff = extend(br.bits(t as u8), t as u8);
                        comps[ci].pred += diff;
                        coef[0] = comps[ci].pred;

                        let mut k = 1usize;
                        let mut guard = 0;
                        while k < 64 {
                            guard += 1;
                            if guard > 64 * max_s {
                                break;
                            }
                            let rs = br.huff(ac_tbl);
                            let r = (rs >> 4) as usize;
                            let s = (rs & 0x0F) as u8;
                            if s == 0 {
                                if r == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += r;
                            if k > 63 {
                                break;
                            }
                            coef[ZIGZAG[k]] = extend(br.bits(s), s);
                            k += 1;
                        }

                        // 反量化 + IDCT
                        let q = &qt[comps[ci].tq];
                        let mut cq = [0i32; 64];
                        for i in 0..64 {
                            cq[i] = coef[i] * q[i] as i32;
                        }
                        idct(&cq, &mut pixels);

                        // 写进平面
                        let stride = comps[ci].stride;
                        let plane = &mut comps[ci].plane;
                        for y in 0..8 {
                            let idx = (by * 8 + y) * stride + bx * 8;
                            plane[idx..idx + 8].copy_from_slice(&pixels[y * 8..y * 8 + 8]);
                        }
                    }
                }
            }
            // Convert this MCU before decoding the next one. A whole 8K image needs
            // only its RGBA output plus these small reusable component buffers.
            let x0 = mx * hmax * 8;
            let y0 = my * vmax * 8;
            for y in 0..(height - y0).min(vmax * 8) {
                for x in 0..(width - x0).min(hmax * 8) {
                    let yv = sample(&comps[0], x, y, hmax, vmax);
                    let (cb, cr) = if comps.len() == 3 {
                        (sample(&comps[1], x, y, hmax, vmax) - 128.0,
                         sample(&comps[2], x, y, hmax, vmax) - 128.0)
                    } else { (0.0, 0.0) };
                    let o = ((y0 + y) * width + x0 + x) * 4;
                    out[o..o + 4].copy_from_slice(&[
                        cl(yv + 1.402 * cr), cl(yv - 0.344_136 * cb - 0.714_136 * cr),
                        cl(yv + 1.772 * cb), 255,
                    ]);
                }
            }
        }
    }

    Ok(Decoded { width: width as u32, height: height as u32, pixels: out })
}

#[inline]
fn cl(v: f32) -> u8 {
    if v <= 0.0 {
        0
    } else if v >= 255.0 {
        255
    } else {
        v as u8
    }
}

/// 按分量的采样因子取平面值（最近邻放大）
fn sample(c: &Component, x: usize, y: usize, hmax: usize, vmax: usize) -> f32 {
    let sx = x * c.h / hmax;
    let sy = y * c.v / vmax;
    let idx = sy * c.stride + sx;
    c.plane.get(idx).copied().unwrap_or(128.0)
}
