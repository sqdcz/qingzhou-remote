//! 无信令直连只接受一次性密码和协助码。

// 保留旧版本的拒绝文案作为协议兼容标记。
pub const LAN_TEMPORARY_DISABLED: &str = "对方已关闭临时密码，无法通过局域网地址直连";
pub const ENABLE_HINT: &str = "请使用电脑首页当前的一次性密码，并确认两台设备处于同一局域网。";

/// Bind a direct device proof to the actual listening socket reached by the viewer.
pub fn device_context(addr: std::net::SocketAddr) -> String {
    format!("lan/{}", std::net::SocketAddr::new(addr.ip().to_canonical(), addr.port()))
}

pub fn lan_code(offered: &str) -> Option<String> {
    let offered = offered.trim();
    if offered.len() == 8 && offered.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Some(offered.to_ascii_lowercase());
    }
    let (left, right) = offered.split_once('-')?;
    if left.len() == 4 && right.len() == 4 && left.bytes().chain(right.bytes()).all(|b| b.is_ascii_alphanumeric()) {
        return Some(offered.to_ascii_uppercase());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_context_normalizes_mapped_addresses_and_binds_port() {
        let context = |addr: &str| device_context(addr.parse().unwrap());
        assert_eq!(context("127.0.0.1:21118"), context("[::ffff:127.0.0.1]:21118"));
        assert_ne!(context("127.0.0.1:21118"), context("127.0.0.1:21119"));
        assert_ne!(context("127.0.0.1:21118"), context("127.0.0.2:21118"));
    }

    #[test]
    fn normalize_temporary_codes() {
        assert_eq!(lan_code("  Ab12CD34 ").as_deref(), Some("ab12cd34"));
        assert_eq!(lan_code(" aB12-cD34 ").as_deref(), Some("AB12-CD34"));
    }

    #[test]
    fn reject_other_inputs() {
        for value in ["", "1234567", "123456789", "abcd!234", "ab-cd1234", "abcd-é12", "fixed password"] {
            assert!(lan_code(value).is_none());
        }
    }
}
