//! 无信令直连只接受一次性密码和协助码。

// 保留旧版本的拒绝文案作为协议兼容标记。
pub const LAN_TEMPORARY_DISABLED: &str = "对方已关闭临时密码，无法通过局域网地址直连";
pub const ENABLE_HINT: &str = "请对方在首页开启“本次局域网协助”，再用新的一次性密码直连。";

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
