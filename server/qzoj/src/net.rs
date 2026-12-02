//! 带帧的 TCP 读写。
//!
//! 协议见 `qzoj_proto`：4 字节长度 + 1 字节类型 + 负载。

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use qzoj_proto::{take_frame, Kind, MAX_FRAME_LEN};

pub struct Framed {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Framed {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: Vec::with_capacity(8 * 1024),
        }
    }

    /// 读一帧。返回 `None` 表示对端正常关闭。
    pub async fn read(&mut self) -> Result<Option<(Kind, Vec<u8>)>, String> {
        loop {
            // 先尝试从已有缓冲里切一帧
            if let Some((kind, payload, used)) = take_frame(&self.buf)? {
                let payload = payload.to_vec();
                self.buf.drain(..used);
                return Ok(Some((kind, payload)));
            }

            if self.buf.len() > MAX_FRAME_LEN + 8 {
                return Err("缓冲超限，可能是畸形数据".into());
            }

            let mut chunk = [0u8; 16 * 1024];
            let n = self.stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok(None);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    pub async fn write(&mut self, kind: Kind, payload: &[u8]) -> Result<(), String> {
        let bytes = qzoj_proto::encode(kind, payload);
        self.stream.write_all(&bytes).await.map_err(|e| e.to_string())
    }

    /// 取出底层 TcpStream（中继配对后要直接接管字节流）
    pub fn into_stream(self) -> TcpStream {
        self.stream
    }

    pub fn into_parts(self) -> (tokio::net::tcp::OwnedReadHalf, tokio::net::tcp::OwnedWriteHalf, Vec<u8>) {
        let (r, w) = self.stream.into_split();
        (r, w, self.buf)
    }
}
