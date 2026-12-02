//! 中继流量计量与配额扣减。
//!
//! 设计约束：
//! 1. 计费依据只能是服务端中继节点统计的转发字节数，客户端上报值不可信。
//! 2. 所有金额与配额换算必须可复现、可单测，不依赖浮点误差累积。
//! 3. 码率档位决定"免费中继"还是"付费中继"，档位由服务端按会话协商码率判定，
//!    不接受客户端自报。

/// 字节数，统一用 u64，避免 i32/u32 溢出（单会话 4GB 以上很常见）。
pub type Bytes = u64;

/// 计费口径：1 GB = 1000 MB = 1_000_000_000 字节（与云厂商流量计费一致）。
pub const BYTES_PER_GB: Bytes = 1_000_000_000;

/// 免费中继码率上限：不超过该值的中继会话不计费。
/// 取 2 Mbps：1080P30 桌面办公画面静态部分多，2 Mbps 可维持可读性。
pub const FREE_BITRATE_CEILING_KBPS: u32 = 2_000;

/// 新用户一次性体验流量：5 GB。
pub const TRIAL_QUOTA_BYTES: Bytes = 5 * BYTES_PER_GB;

/// 码率档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitrateTier {
    /// 低码率：免费中继。
    Free,
    /// 高码率：消耗配额或按量计费。
    Paid,
}

impl BitrateTier {
    /// 按服务端实测会话码率（kbps）判定档位。边界值归入免费档。
    pub fn from_kbps(kbps: u32) -> Self {
        if kbps <= FREE_BITRATE_CEILING_KBPS {
            BitrateTier::Free
        } else {
            BitrateTier::Paid
        }
    }

    /// 该档位的中继是否计费。
    pub fn billable(self) -> bool {
        matches!(self, BitrateTier::Paid)
    }
}

/// 会话结束时的计量结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCharge {
    /// 本次会话中继转发的计费字节数；免费档为 0。
    pub billable_bytes: Bytes,
    /// 从配额中扣除的字节数。
    pub deducted_from_quota: Bytes,
    /// 配额不足时，超出配额的部分（转为待支付）；免费档为 0。
    pub overage_bytes: Bytes,
    /// 结算后剩余配额。
    pub quota_remaining: Bytes,
    /// 本次会话是否计费。
    pub billable: bool,
}

/// 账户配额状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    pub remaining: Bytes,
}

impl Quota {
    /// 新账号初始配额。
    pub fn new_account() -> Self {
        Quota {
            remaining: TRIAL_QUOTA_BYTES,
        }
    }

    pub fn from_bytes(remaining: Bytes) -> Self {
        Quota { remaining }
    }
}

/// 结算法则（纯函数）：
/// - 免费档：不计费、不扣配额，余量不变。
/// - 付费档：先扣配额，扣完为止；不足部分记为超量（不允许配额变负）。
/// - 同一字节不会被同时计入"已扣配额"和"超量"。
pub fn settle(
    quota: Quota,
    tier: BitrateTier,
    relayed_bytes: Bytes,
) -> (SessionCharge, Quota) {
    if !tier.billable() {
        return (
            SessionCharge {
                billable_bytes: 0,
                deducted_from_quota: 0,
                overage_bytes: 0,
                quota_remaining: quota.remaining,
                billable: false,
            },
            quota,
        );
    }

    let deducted = relayed_bytes.min(quota.remaining);
    let overage = relayed_bytes - deducted;
    let remaining = quota.remaining - deducted;

    (
        SessionCharge {
            billable_bytes: relayed_bytes,
            deducted_from_quota: deducted,
            overage_bytes: overage,
            quota_remaining: remaining,
            billable: true,
        },
        Quota::from_bytes(remaining),
    )
}

/// 多会话累加结算（同一分钟窗内的分流可能产生多个会话）。
pub fn settle_many(
    quota: Quota,
    sessions: &[(BitrateTier, Bytes)],
) -> (Vec<SessionCharge>, Quota) {
    let mut current = quota;
    let mut out = Vec::with_capacity(sessions.len());
    for (tier, bytes) in sessions {
        let (charge, next) = settle(current, *tier, *bytes);
        out.push(charge);
        current = next;
    }
    (out, current)
}

/// 按码率估算给定字节对应的会话时长（秒）。用于产品侧展示"5GB 够用多久"。
pub fn estimate_seconds(bytes: Bytes, kbps: u32) -> f64 {
    if kbps == 0 {
        return f64::INFINITY;
    }
    let bytes_per_sec = kbps as f64 * 1000.0 / 8.0;
    bytes as f64 / bytes_per_sec
}

/// 码率换算：kbps -> 每小时消耗字节数。
pub fn bytes_per_hour(kbps: u32) -> Bytes {
    (kbps as u64) * 1000 / 8 * 3600
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_boundary_is_inclusive_free() {
        assert_eq!(BitrateTier::from_kbps(1999), BitrateTier::Free);
        assert_eq!(BitrateTier::from_kbps(2000), BitrateTier::Free);
        assert_eq!(BitrateTier::from_kbps(2001), BitrateTier::Paid);
        assert_eq!(BitrateTier::from_kbps(8000), BitrateTier::Paid);
    }

    #[test]
    fn free_tier_never_charges_and_never_touches_quota() {
        let q = Quota::new_account();
        let (charge, next) = settle(q, BitrateTier::Free, 10 * BYTES_PER_GB);
        assert!(!charge.billable);
        assert_eq!(charge.billable_bytes, 0);
        assert_eq!(charge.deducted_from_quota, 0);
        assert_eq!(charge.overage_bytes, 0);
        assert_eq!(next.remaining, TRIAL_QUOTA_BYTES);
    }

    #[test]
    fn paid_tier_deducts_from_quota() {
        let q = Quota::new_account(); // 5GB
        let (charge, next) = settle(q, BitrateTier::Paid, 2 * BYTES_PER_GB);
        assert!(charge.billable);
        assert_eq!(charge.billable_bytes, 2 * BYTES_PER_GB);
        assert_eq!(charge.deducted_from_quota, 2 * BYTES_PER_GB);
        assert_eq!(charge.overage_bytes, 0);
        assert_eq!(next.remaining, 3 * BYTES_PER_GB);
    }

    #[test]
    fn paid_tier_overage_does_not_go_negative() {
        let q = Quota::new_account(); // 5GB
        let (charge, next) = settle(q, BitrateTier::Paid, 8 * BYTES_PER_GB);
        assert_eq!(charge.deducted_from_quota, 5 * BYTES_PER_GB);
        assert_eq!(charge.overage_bytes, 3 * BYTES_PER_GB);
        assert_eq!(next.remaining, 0);
        // 不变量：扣配额 + 超量 == 计费字节
        assert_eq!(
            charge.deducted_from_quota + charge.overage_bytes,
            charge.billable_bytes
        );
    }

    #[test]
    fn exhausted_quota_all_overage() {
        let q = Quota::from_bytes(0);
        let (charge, next) = settle(q, BitrateTier::Paid, 1 * BYTES_PER_GB);
        assert_eq!(charge.deducted_from_quota, 0);
        assert_eq!(charge.overage_bytes, BYTES_PER_GB);
        assert_eq!(next.remaining, 0);
    }

    #[test]
    fn settle_many_is_sequential_and_never_negative() {
        let q = Quota::from_bytes(3 * BYTES_PER_GB);
        let (charges, next) = settle_many(
            q,
            &[
                (BitrateTier::Paid, 2 * BYTES_PER_GB),
                (BitrateTier::Free, 50 * BYTES_PER_GB),
                (BitrateTier::Paid, 2 * BYTES_PER_GB),
            ],
        );
        assert_eq!(charges.len(), 3);
        assert_eq!(charges[0].deducted_from_quota, 2 * BYTES_PER_GB);
        assert_eq!(charges[1].deducted_from_quota, 0); // 免费档不扣
        assert_eq!(charges[2].deducted_from_quota, 1 * BYTES_PER_GB);
        assert_eq!(charges[2].overage_bytes, 1 * BYTES_PER_GB);
        assert_eq!(next.remaining, 0);
    }

    #[test]
    fn trial_quota_duration_matches_manual_calc() {
        // 5GB @ 2Mbps ≈ 5.56 小时；@ 4Mbps ≈ 2.78 小时；@ 8Mbps ≈ 1.39 小时
        let h = estimate_seconds(TRIAL_QUOTA_BYTES, 2000) / 3600.0;
        assert!((h - 5.555).abs() < 0.01, "got {h}");
        let h4 = estimate_seconds(TRIAL_QUOTA_BYTES, 4000) / 3600.0;
        assert!((h4 - 2.777).abs() < 0.01, "got {h4}");
        let h8 = estimate_seconds(TRIAL_QUOTA_BYTES, 8000) / 3600.0;
        assert!((h8 - 1.388).abs() < 0.01, "got {h8}");
    }

    #[test]
    fn bytes_per_hour_matches_manual() {
        // 2Mbps = 250KB/s = 900MB/h
        assert_eq!(bytes_per_hour(2000), 900_000_000);
        // 8Mbps = 1MB/s = 3.6GB/h
        assert_eq!(bytes_per_hour(8000), 3_600_000_000);
    }

    #[test]
    fn zero_kbps_is_infinite_duration_not_panic() {
        assert!(estimate_seconds(BYTES_PER_GB, 0).is_infinite());
    }
}
