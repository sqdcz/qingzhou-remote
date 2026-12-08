//! 端到端加密：ChaCha20-Poly1305。
//!
//! 密钥由会话密码派生，只有通信双方知道；中继只看到明文 kind（用于计费）
//! 和密文 payload，无法还原画面与输入。
//!
//! 每个方向的 nonce = 8 字节序号 + 4 字节方向标识，
//! 序号单调递增，Same Key + Same Nonce 绝不复用（AEAD 的硬性要求）。

use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use sha2::{Digest, Sha256};

use crate::SessionId;

pub fn random_secret() -> [u8; 32] {
    ChaCha20Poly1305::generate_key(&mut chacha20poly1305::aead::OsRng).into()
}

/// Bind the host-generated nonce to the viewer’s own dial target and authenticated session.
pub fn bound_device_challenge(nonce: &[u8; 32], host_id: &str, session: SessionId) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"qingzhou-paired-host-v1");
    h.update(session.to_be_bytes());
    h.update(nonce);
    h.update(host_id.as_bytes());
    h.finalize().into()
}

fn device_proof_message(challenge: &[u8; 32]) -> Vec<u8> {
    [b"qingzhou-device-proof-v1".as_slice(), challenge].concat()
}

pub fn sign_device_challenge(seed: &[u8; 32], challenge: &[u8; 32]) -> crate::Control {
    use ed25519_dalek::{Signer, SigningKey};
    let signing = SigningKey::from_bytes(seed);
    crate::Control::DeviceProof { key: signing.verifying_key().to_bytes(),
        signature: signing.sign(&device_proof_message(challenge)).to_bytes().to_vec() }
}

pub fn verified_device_key(challenge: &[u8; 32], proof: crate::Control) -> Option<[u8; 32]> {
    use ed25519_dalek::{Signature, VerifyingKey};
    let crate::Control::DeviceProof { key, signature } = proof else { return None; };
    VerifyingKey::from_bytes(&key).ok()?.verify_strict(&device_proof_message(challenge), &Signature::from_slice(&signature).ok()?).ok()?;
    Some(key)
}

/// 从密码派生 32 字节密钥
pub fn derive_key(password: &str, session: SessionId) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"qingzhou-e2ee-v1");
    h.update(session.to_be_bytes());
    h.update(password.trim().as_bytes());
    let out = h.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

/// 数据通道握手用的密码摘要。
///
/// 和 `derive_key` 分开派生，原因有两条：
/// 1. 这条摘要在数据通道上**明文**传输（握手时双方还没谈好密钥），
///    如果直接拿加密密钥当摘要，等于把密钥送给任何抓包的人；
/// 2. 绑定会话号，换个会话同一条摘要就失效，防跨会话重放。
///
/// 桌面端与安卓端都用这一个实现，保证两端算出来的字节完全一致——
/// 各写一份必然会在某次改动后对不上，症状是"莫名其妙握不上手"。
pub fn auth_digest(password: &str, session: SessionId) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"qingzhou-auth-v1");
    h.update(session.to_be_bytes());
    h.update(password.trim().as_bytes());
    let out = h.finalize();
    let mut d = [0u8; 32];
    d.copy_from_slice(&out);
    d
}

/// 有状态的加密器：加密时自动编号，解密时校验编号
pub struct Cipher {
    enc: ChaCha20Poly1305,
    dec: ChaCha20Poly1305,
    /// 本方向发送序号
    tx_seq: u64,
    /// 期望的对端接收序号（简单严格递增；乱序帧会被丢弃）
    rx_seq: u64,
    /// 我是不是发起方（决定 nonce 的方向位）
    initiator: bool,
}

impl Cipher {
    pub fn new(key: &[u8; 32], initiator: bool) -> Self {
        Self {
            enc: ChaCha20Poly1305::new(key.into()),
            dec: ChaCha20Poly1305::new(key.into()),
            tx_seq: 0,
            rx_seq: 0,
            initiator,
        }
    }

    fn nonce(&self, seq: u64, outgoing: bool) -> Nonce {
        // 方向位：发起方发=0，发起方收=1；被控方反过来
        let dir = if self.initiator == outgoing { 0u32 } else { 1u32 };
        let mut n = [0u8; 12];
        n[..8].copy_from_slice(&seq.to_be_bytes());
        n[8..].copy_from_slice(&dir.to_be_bytes());
        *Nonce::from_slice(&n)
    }

    /// 加密：返回 [8 字节序号][密文+tag]
    pub fn encrypt(&mut self, plain: &[u8]) -> Vec<u8> {
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.wrapping_add(1);
        let nonce = self.nonce(seq, true);
        let ct = self.enc.encrypt(&nonce, plain).unwrap_or_default();
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq.to_be_bytes());
        out.extend_from_slice(&ct);
        out
    }

    /// 解密：序号可以跳（容忍丢帧），但必须 >= 期望值且能解开
    pub fn decrypt(&mut self, wire: &[u8]) -> Result<Vec<u8>, String> {
        if wire.len() < 8 + 16 {
            return Err("密文太短".into());
        }
        let seq = u64::from_be_bytes([wire[0], wire[1], wire[2], wire[3], wire[4], wire[5], wire[6], wire[7]]);
        if seq < self.rx_seq {
            return Err("重放或乱序帧".into());
        }
        let nonce = self.nonce(seq, false);
        let plain = self.dec.decrypt(&nonce, &wire[8..])
            .map_err(|_| "解密失败（密钥不符或数据被篡改）".to_string())?;
        self.rx_seq = seq.wrapping_add(1);
        Ok(plain)
    }

    pub fn enabled(&self) -> bool { true }
}
