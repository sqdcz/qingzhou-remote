//! 视频解码：按握手协商出来的编码选解码器。
//!
//! 两种编码的差别不只是压缩率：
//! - **JPEG** 是逐帧独立解码，来一块解一块，天然支持"只发变化矩形"；
//! - **H.264** 有帧间参考，解码器必须按顺序喂，丢帧会花屏直到下一个关键帧。
//!   所以这里持有一个有状态的解码器，而不是像 JPEG 那样每帧新建。
//!
//! 安卓端不用这份代码——它走系统 MediaCodec 硬解，省电也更快。

use openh264::formats::YUVSource;

use qzoj_proto::CODEC_H264;

use super::jpegdec::{self, Decoded};

#[inline]
fn bt601_rgba(y: u8, cb: u8, cr: u8) -> [u8; 4] {
    let luma = 298 * (y as i32 - 16) + 128;
    let u = cb as i32 - 128;
    let v = cr as i32 - 128;
    let channel = |n: i32| ((n >> 8).clamp(0, 255)) as u8;
    [channel(luma + 409 * v), channel(luma - 100 * u - 208 * v), channel(luma + 516 * u), 255]
}

pub struct Decoder {
    /// H.264 解码器只有协商到该编码时才创建
    h264: Option<openh264::decoder::Decoder>,
}

impl Decoder {
    pub fn new(codec: u8) -> Self {
        let h264 = if codec == CODEC_H264 {
            match openh264::decoder::Decoder::new() {
                Ok(d) => Some(d),
                Err(e) => {
                    crate::app::log_line(&format!("H.264 解码器启动失败（{e}），按 JPEG 处理"));
                    None
                }
            }
        } else {
            None
        };
        Self { h264 }
    }

    /// 解一帧。返回 `Ok(None)` 表示这一包还没凑成一帧（H.264 会缓冲）。
    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Decoded>, String> {
        if data.starts_with(&[0xff, 0xd8]) {
            return jpegdec::decode(data).map(Some);
        }
        if let Some(d) = self.h264.as_mut() {
            let yuv = d.decode(data).map_err(|e| format!("H.264 解码失败：{e}"))?;
            let Some(yuv) = yuv else { return Ok(None) };
            let (w, h) = yuv.dimensions();
            if !qzoj_proto::valid_video_size(w as u32, h as u32) { return Err("H.264 尺寸越界".into()); }
            let mut pixels = vec![0u8; w * h * 4];
            // openh264 0.6 的 read_rgb8 输出 BT.601 视频范围，write_rgba8
            // 却按全范围转换；直接调用会把 RGB 黑白压成约 16..235。
            let (ys, us, vs) = yuv.strides();
            let (yp, up, vp) = (yuv.y(), yuv.u(), yuv.v());
            for (row, out) in pixels.chunks_exact_mut(w * 4).enumerate() {
                for (x, pixel) in out.chunks_exact_mut(4).enumerate() {
                    pixel.copy_from_slice(&bt601_rgba(
                        yp[row * ys + x], up[row / 2 * us + x / 2], vp[row / 2 * vs + x / 2],
                    ));
                }
            }
            return Ok(Some(Decoded { width: w as u32, height: h as u32, pixels }));
        }
        jpegdec::decode(data).map(Some)
    }
}
