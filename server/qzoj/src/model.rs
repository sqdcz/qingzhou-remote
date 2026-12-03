//! 服务端内部与后台接口用的数据结构。

use serde::Serialize;

/// 注册时客户端发来的信息（在 proto::Hello 基础上加服务端关心的字段）
#[derive(Debug, Clone)]
pub struct DeviceHello {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct QuotaView {
    pub device_id: String,
    pub trial_total: u64,
    pub trial_used: u64,
    pub trial_left: u64,
    pub paid_left: u64,
    pub total_left: u64,
    pub trial_expire: i64,
    /// 体验流量用完且没有付费余额
    pub over: bool,
    /// 该设备免计费（全局开关或单设备豁免）
    pub unlimited: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub devices_total: i64,
    pub devices_online: i64,
    pub devices_new_today: i64,
    pub sessions_today: i64,
    pub sessions_active: i64,
    pub relay_bytes_today: u64,
    pub revenue_cents: i64,
    pub p2p_sessions_today: i64,
    pub relay_sessions_today: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceRow {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub version: String,
    pub created_at: i64,
    pub last_seen: i64,
    pub online: bool,
    pub banned: bool,
    pub used_bytes: u64,
    pub paid_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    pub sid: u64,
    pub from_id: String,
    pub to_id: String,
    pub from_name: String,
    pub to_name: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub relayed_bytes: u64,
    pub avg_kbps: i64,
    pub transport: String,
    pub result: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderRow {
    pub id: i64,
    pub device_id: String,
    pub device_name: String,
    pub plan: String,
    pub plan_name: String,
    pub amount_cents: i64,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanRow {
    pub code: String,
    pub name: String,
    pub price_cents: i64,
    pub months: i64,
    pub quota_gb: i64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EventRow {
    pub level: String,
    pub kind: String,
    pub msg: String,
    pub at: i64,
}
