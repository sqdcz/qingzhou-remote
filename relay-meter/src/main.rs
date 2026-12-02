//! 命令行入口：用于本机验证计量规则与展示"5GB 够用多久"。

use relay_meter::*;

fn main() {
    println!("=== 体验流量与码率关系（一次性 5GB）===");
    for kbps in [1_000u32, 2_000, 4_000, 8_000, 20_000] {
        let hours = estimate_seconds(TRIAL_QUOTA_BYTES, kbps) / 3600.0;
        let tier = BitrateTier::from_kbps(kbps);
        println!(
            "  {:>6} kbps ({:?}) -> 5GB 可用 {:>5.2} 小时，每小时消耗 {:>6.2} GB",
            kbps,
            tier,
            hours,
            bytes_per_hour(kbps) as f64 / BYTES_PER_GB as f64
        );
    }

    println!("\n=== 结算演算 ===");
    let mut quota = Quota::new_account();
    let sessions = [
        (2_000u32, 300 * 1_000_000u64), // 低码率 300MB
        (8_000u32, 3_000 * 1_000_000u64), // 高码率 3GB
        (8_000u32, 4_000 * 1_000_000u64), // 高码率 4GB（配额将耗尽）
    ];
    for (i, (kbps, bytes)) in sessions.iter().enumerate() {
        let tier = BitrateTier::from_kbps(*kbps);
        let (c, next) = settle(quota, tier, *bytes);
        println!(
            "  会话{} {}kbps 中继 {:.2}GB -> 计费 {:.2}GB，扣配额 {:.2}GB，超量 {:.2}GB，剩余 {:.2}GB",
            i + 1,
            kbps,
            *bytes as f64 / 1e9,
            c.billable_bytes as f64 / 1e9,
            c.deducted_from_quota as f64 / 1e9,
            c.overage_bytes as f64 / 1e9,
            c.quota_remaining as f64 / 1e9
        );
        quota = next;
    }
}
