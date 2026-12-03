//! 访问控制：后台白名单 + 按设备中继限速。
//!
//! ## 为什么白名单要能「救回来」
//!
//! 后台一开白名单，配置错了就把自己锁在外面了——这时候只能 SSH 上去改数据库，
//! 体验极差。所以规则是：**白名单为空 = 不限制**。想锁死自己得先明确地把
//! 自己的 IP 加进去。另外 127.0.0.1 / ::1 永远放行，SSH 隧道随时能进。
//!
//! ## 限速为什么按会话算而不是按设备算
//!
//! 设备可能同时有两个会话（一台被人看，同时自己在看别人）。按设备算会出现
//! 「两个会话抢一份额度，各自只有一半」的怪现象，用户完全无法预期。
//! 按会话算就是「每个连接最多这么快」，符合直觉。

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::db::{self, Db};

/// 单会话码率（kbps）上限。0 或缺失 = 不限
pub const KEY_SPEED: &str = "speed_kbps";
/// 后台访问白名单，逗号分隔的 IP 或 CIDR
pub const KEY_WHITELIST: &str = "admin_whitelist";

/// 读写设置项的薄封装，避免各处重复 parse
pub fn speed_limit(db: &Db) -> u32 {
    db::get_setting(db, KEY_SPEED)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0)
}

pub fn set_speed_limit(db: &Db, kbps: u32) {
    db::set_setting(db, KEY_SPEED, &kbps.to_string());
}

pub fn whitelist_raw(db: &Db) -> String {
    db::get_setting(db, KEY_WHITELIST).unwrap_or_default()
}

pub fn set_whitelist(db: &Db, raw: &str) {
    // 顺手清洗：去掉空白项、统一换行转逗号，免得用户从文档里复制来带换行的
    let cleaned: Vec<String> = raw
        .split(['\n', ',', ';'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    db::set_setting(db, KEY_WHITELIST, &cleaned.join(","));
}

/* ==========================================================================
   白名单匹配
   ========================================================================== */

/// 一条规则：单个 IP 或 `a.b.c.d/nn` 网段
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    V4 { base: u32, bits: u8 },
    V6 { base: u128, bits: u8 },
}

impl Rule {
    /// 解析一条规则。看不懂就返回 None——**宁可少放行，不可多放行**
    pub fn parse(s: &str) -> Option<Rule> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        // IPv6 里有冒号，不能再按 ':' 切端口；先看有没有斜杠
        let (addr_part, bits_part) = match s.split_once('/') {
            Some((a, b)) => (a, Some(b)),
            None => (s, None),
        };
        let ip: IpAddr = addr_part.parse().ok()?;
        match ip {
            IpAddr::V4(v4) => {
                let bits = match bits_part {
                    Some(b) => b.parse::<u8>().ok()?,
                    None => 32,
                };
                if bits > 32 {
                    return None;
                }
                // /0 会匹配所有地址，等于关掉白名单，而用户多半是手滑。
                // 真要全放行应该清空白名单——那条路是显式的。
                if bits == 0 {
                    return None;
                }
                Some(Rule::V4 { base: u32::from(v4), bits })
            }
            IpAddr::V6(v6) => {
                let bits = match bits_part {
                    Some(b) => b.parse::<u8>().ok()?,
                    None => 128,
                };
                if bits > 128 || bits == 0 {
                    return None;
                }
                Some(Rule::V6 { base: u128::from(v6), bits })
            }
        }
    }

    pub fn matches(&self, ip: IpAddr) -> bool {
        match (self, ip) {
            (Rule::V4 { base, bits }, IpAddr::V4(v4)) => {
                let mask = if *bits == 0 { 0 } else { u32::MAX << (32 - *bits) };
                (u32::from(v4) & mask) == (*base & mask)
            }
            (Rule::V6 { base, bits }, IpAddr::V6(v6)) => {
                let mask = if *bits == 0 { 0 } else { u128::MAX << (128 - *bits) };
                (u128::from(v6) & mask) == (*base & mask)
            }
            _ => false,
        }
    }
}

/// 解析整个白名单字符串
pub fn parse_rules(raw: &str) -> Vec<Rule> {
    raw.split([',', '\n', ';'])
        .filter_map(Rule::parse)
        .collect()
}

/// 判断一个来源 IP 能不能进后台。
///
/// - 白名单为空 → 放行（默认不限，见模块注释）
/// - 本机回环 → 永远放行（SSH 隧道兜底）
pub fn allow_admin(raw: &str, ip: IpAddr) -> bool {
    // IPv4-mapped IPv6（::ffff:1.2.3.4）统一折回 v4，否则规则写了 v4 网段匹配不上
    let ip = match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v => v,
    };
    if ip.is_loopback() {
        return true;
    }
    // 先看"用户到底写没写东西"，不能看"解析出几条规则"。
    // 写成 `1.2.3.4/40`（超了）时解析结果是空集，若按空集判断就会退化成
    // "谁都能进"——那等于白名单配置错了反而把门打开，最坏的一种失败方向。
    let wrote_something = raw.split([',', '\n', ';']).any(|s| !s.trim().is_empty());
    if !wrote_something {
        return true;
    }
    parse_rules(raw).iter().any(|r| r.matches(ip))
}

/* ==========================================================================
   令牌桶限速
   ========================================================================== */

/// 一个会话的限速器：按字节计，桶容量等于 1 秒的额度。
///
/// 用**固定速率补充 + 容量 1 秒**而不是瞬间清零：允许短时突发（比如一个关键帧
/// 就要 800KB），否则一帧大图就会被切成好几秒发不完，画面直接卡死。
pub struct Throttle {
    /// 每秒允许的字节数，0 = 不限
    rate: u64,
    /// 当前可用字节
    tokens: f64,
    last: Instant,
}

impl Throttle {
    pub fn new(kbps: u32) -> Self {
        // kbps 是「千比特每秒」，换成字节要 /8
        let rate = (kbps as u64) * 1000 / 8;
        Self { rate, tokens: rate as f64, last: Instant::now() }
    }

    pub fn unlimited(&self) -> bool {
        self.rate == 0
    }

    /// 记账并返回需要等多久才能发这么多字节。
    /// 返回 `Duration::ZERO` 表示立刻可发。
    pub fn cost(&mut self, bytes: usize) -> Duration {
        if self.rate == 0 {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + dt * self.rate as f64).min(self.rate as f64);

        let need = bytes as f64;
        if self.tokens >= need {
            self.tokens -= need;
            return Duration::ZERO;
        }
        let short = need - self.tokens;
        self.tokens = 0.0;
        Duration::from_secs_f64(short / self.rate as f64)
    }
}

/// 会话 id -> 限速器。中继断开时要 remove，不然跑久了会攒一堆
pub struct SpeedTable {
    inner: Mutex<HashMap<u64, Throttle>>,
}

impl SpeedTable {
    pub fn new() -> Self {
        Self { inner: Mutex::new(HashMap::new()) }
    }

    pub fn get(&self, session: u64, kbps: u32) -> Duration {
        self.charge(session, kbps, 0)
    }

    /// 按帧收账
    pub fn charge(&self, session: u64, kbps: u32, bytes: usize) -> Duration {
        let mut g = match self.inner.lock() {
            Ok(v) => v,
            Err(p) => p.into_inner(),
        };
        match g.get_mut(&session) {
            // 中途改了限速值就重建，免得老桶一直按老速率跑
            Some(t) if (t.rate == 0) == (kbps == 0) && t.rate == (kbps as u64) * 1000 / 8 => {
                t.cost(bytes)
            }
            _ => {
                let mut t = Throttle::new(kbps);
                let d = t.cost(bytes);
                g.insert(session, t);
                d
            }
        }
    }

    pub fn forget(&self, session: u64) {
        if let Ok(mut g) = self.inner.lock() {
            g.remove(&session);
        }
    }
}

impl Default for SpeedTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitelist_empty_means_open() {
        assert!(allow_admin("", "8.8.8.8".parse().unwrap()));
        assert!(allow_admin("  ", "8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn whitelist_ip_and_cidr() {
        let raw = "10.0.0.0/8, 192.168.1.5";
        assert!(allow_admin(raw, "10.9.9.9".parse().unwrap()));
        assert!(allow_admin(raw, "192.168.1.5".parse().unwrap()));
        assert!(!allow_admin(raw, "192.168.1.6".parse().unwrap()));
        assert!(!allow_admin(raw, "11.0.0.1".parse().unwrap()));
    }

    #[test]
    fn loopback_always_allowed() {
        // 配置错了也要留一条后路
        assert!(allow_admin("1.2.3.4", "127.0.0.1".parse().unwrap()));
        assert!(allow_admin("1.2.3.4", "::1".parse().unwrap()));
    }

    #[test]
    fn ipv4_mapped_is_normalized() {
        let raw = "10.0.0.0/8";
        let mapped: IpAddr = "::ffff:10.1.2.3".parse().unwrap();
        assert!(allow_admin(raw, mapped));
    }

    #[test]
    fn bad_rule_does_not_open_everything() {
        // 写错一条规则，不应该变成"谁都能进"
        assert!(!allow_admin("垃圾,1.2.3.4/40", "8.8.8.8".parse().unwrap()));
        assert!(!allow_admin("垃圾,1.2.3.4/40", "1.2.3.4".parse().unwrap()));
        // 但正确的那条仍然生效
        assert!(allow_admin("垃圾,1.2.3.4", "1.2.3.4".parse().unwrap()));
    }

    #[test]
    fn slash_zero_is_refused() {
        // /0 匹配一切，等于关白名单。手滑写成 /0 不该把后台敞开
        assert!(!allow_admin("0.0.0.0/0", "8.8.8.8".parse().unwrap()));
        assert!(!allow_admin("::/0", "2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn throttle_allows_burst_then_limits() {
        // 100 kbps ≈ 12500 字节/秒
        let mut t = Throttle::new(100);
        assert_eq!(t.cost(12_500), Duration::ZERO, "一秒的额度应该能一次发完");
        let wait = t.cost(12_500);
        assert!(wait > Duration::from_millis(900), "额度用完后要等约 1 秒，实际 {wait:?}");
    }

    #[test]
    fn throttle_zero_means_unlimited() {
        let mut t = Throttle::new(0);
        assert!(t.unlimited());
        assert_eq!(t.cost(100 * 1024 * 1024), Duration::ZERO);
    }

    #[test]
    fn speed_table_forgets() {
        let tb = SpeedTable::new();
        let _ = tb.charge(7, 100, 1000);
        tb.forget(7);
        assert!(tb.inner.lock().unwrap().is_empty());
    }
}
