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
        if let Some(d) = self.h264.as_mut() {
            let yuv = d.decode(data).map_err(|e| format!("H.264 解码失败：{e}"))?;
            let Some(yuv) = yuv else { return Ok(None) };
            let (w, h) = yuv.dimensions();
            let mut pixels = vec![0u8; w * h * 4];
            yuv.write_rgba8(&mut pixels);
            return Ok(Some(Decoded { width: w as u32, height: h as u32, pixels }));
        }
        jpegdec::decode(data).map(Some)
    }
}
