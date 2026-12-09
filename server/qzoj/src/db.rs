//! 存储层：设备、配额、会话、订单。
//!
//! 用 SQLite 单文件，WAL 模式。所有写操作走同一个 `Mutex<Connection>`，
//! 对一款远控软件的量级（万级设备）完全够用，比引入连接池简单得多。

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, Row};

use crate::model::*;

pub type Db = Arc<Mutex<Connection>>;

pub fn open(path: &Path, signal_wal_normal: bool) -> Result<Db, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    if signal_wal_normal {
        let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err("QZOJ_SIGNAL_WAL_NORMAL requires WAL mode".into());
        }
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| e.to_string())?;
    }
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| e.to_string())?;
    // 创建表、索引和初始套餐共用一次提交；失败时整批回滚。
    let migration = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    migrate(&migration)?;
    crate::account::migrate(&migration).map_err(|e| e.to_string())?;
    migration.commit().map_err(|e| e.to_string())?;
    Ok(Arc::new(Mutex::new(conn)))
}

fn migrate(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS devices (
            id            TEXT PRIMARY KEY,
            name          TEXT NOT NULL,
            platform      TEXT NOT NULL,
            version       TEXT NOT NULL DEFAULT '',
            created_at    INTEGER NOT NULL,
            last_seen     INTEGER NOT NULL,
            online        INTEGER NOT NULL DEFAULT 0,
            banned        INTEGER NOT NULL DEFAULT 0
        );

        -- 每台设备的流量账本。trial_granted 表示体验流量是否已发放
        CREATE TABLE IF NOT EXISTS quotas (
            device_id     TEXT PRIMARY KEY REFERENCES devices(id) ON DELETE CASCADE,
            trial_granted INTEGER NOT NULL DEFAULT 0,
            used_bytes    INTEGER NOT NULL DEFAULT 0,
            paid_bytes    INTEGER NOT NULL DEFAULT 0,
            trial_expire  INTEGER NOT NULL DEFAULT 0,
            updated_at    INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS sessions (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            sid           INTEGER NOT NULL,
            from_id       TEXT NOT NULL,
            to_id         TEXT NOT NULL,
            started_at    INTEGER NOT NULL,
            ended_at      INTEGER,
            relayed_bytes INTEGER NOT NULL DEFAULT 0,
            avg_kbps      INTEGER NOT NULL DEFAULT 0,
            transport     TEXT NOT NULL DEFAULT 'p2p',
            result        TEXT NOT NULL DEFAULT 'ok'
        );
        CREATE INDEX IF NOT EXISTS idx_sessions_started ON sessions(started_at DESC);
        CREATE INDEX IF NOT EXISTS idx_sessions_from ON sessions(from_id);

        -- 中继逐段上报的明细，用于核对 sessions.relayed_bytes
        CREATE TABLE IF NOT EXISTS relay_log (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            sid           INTEGER NOT NULL,
            bytes         INTEGER NOT NULL,
            kbps          INTEGER NOT NULL,
            billable      INTEGER NOT NULL,
            at            INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_relay_at ON relay_log(at DESC);

        CREATE TABLE IF NOT EXISTS plans (
            code          TEXT PRIMARY KEY,
            name          TEXT NOT NULL,
            price_cents   INTEGER NOT NULL,
            months        INTEGER NOT NULL DEFAULT 0,
            quota_gb      INTEGER NOT NULL DEFAULT 0,
            note          TEXT NOT NULL DEFAULT ''
        );

        CREATE TABLE IF NOT EXISTS orders (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            device_id     TEXT NOT NULL,
            plan          TEXT NOT NULL,
            amount_cents  INTEGER NOT NULL,
            status        TEXT NOT NULL DEFAULT 'paid',
            created_at    INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_orders_at ON orders(created_at DESC);

        CREATE TABLE IF NOT EXISTS events (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            level         TEXT NOT NULL,
            kind          TEXT NOT NULL,
            msg           TEXT NOT NULL,
            at            INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_events_at ON events(at DESC);
        "#,
    )
    .map_err(|e| e.to_string())?;

    // 内置套餐：和 README 里的商业模型一致
    let plans = [
        ("trial", "体验流量", 0i64, 0i64, 5i64, "新用户一次性 5 GB，30 天有效"),
        ("month", "月度会员", 1200, 1, 100, "高码率中继 100 GB"),
        ("year", "年度会员", 9900, 12, 1500, "高码率中继 1.5 TB"),
        ("lifetime", "永久会员", 59800, 0, 0, "终身 7 折，不含流量"),
        ("gb10", "流量包 10 GB", 600, 0, 10, "按量补充，永久有效"),
        ("gb100", "流量包 100 GB", 5000, 0, 100, "按量补充，永久有效"),
    ];
    for (code, name, price, months, gb, note) in plans {
        conn.execute(
            "INSERT OR IGNORE INTO plans(code,name,price_cents,months,quota_gb,note) VALUES(?1,?2,?3,?4,?5,?6)",
            params![code, name, price, months, gb, note],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/* ---------------- 设备 ---------------- */

/// 注册或更新设备。首次出现时发体验流量。
pub fn upsert_device(db: &Db, hello: &DeviceHello) -> Result<(), String> {
    let mut database = db.lock().unwrap();
    let conn = database.transaction().map_err(|e| e.to_string())?;
    let ts = now();
    conn.execute(
        "INSERT INTO devices(id,name,platform,version,created_at,last_seen,online)
         VALUES(?1,?2,?3,?4,?5,?5,1)
         ON CONFLICT(id) DO UPDATE SET name=?2, platform=?3, version=?4, last_seen=?5, online=1",
        params![hello.id, hello.name, hello.platform, hello.version, ts],
    )
    .map_err(|e| e.to_string())?;

    // 新设备：开配额账本并发放体验流量
    let inserted = conn.execute(
        "INSERT INTO quotas(device_id,trial_granted,used_bytes,paid_bytes,trial_expire,updated_at)
         VALUES(?1,?2,0,0,?3,?4) ON CONFLICT(device_id) DO NOTHING",
        params![hello.id, qzoj_proto::TRIAL_QUOTA_BYTES as i64, ts + 30 * 86400, ts],
    ).map_err(|e| e.to_string())?;
    if inserted == 1 {
        conn.execute(
            "INSERT INTO events(level,kind,msg,at) VALUES('info','device',?1,?2)",
            params![format!("新设备接入：{}（{}）", hello.id, hello.name), ts],
        )
        .map_err(|e| e.to_string())?;
    }
    // 上线审计与设备更新共用一次 WAL 提交，避免在发回 HelloAck 前再次等待云盘。
    conn.execute(
        "INSERT INTO events(level,kind,msg,at) VALUES('info','device',?1,?2)",
        params![format!("{} 上线（{}）", hello.id, hello.name), ts],
    ).map_err(|e| e.to_string())?;
    conn.commit().map_err(|e| e.to_string())
}

pub fn set_offline(db: &Db, id: &str) {
    let conn = db.lock().unwrap();
    let _ = conn.execute("UPDATE devices SET online=0, last_seen=?2 WHERE id=?1", params![id, now()]);
}

// Separate WAL snapshot: a blocked presence writer must not delay this policy lookup.
pub fn check_banned_read_only(path: &Path, id: &str) -> Result<bool, String> {
    use rusqlite::{OpenFlags, OptionalExtension};
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_millis(500)).map_err(|e| e.to_string())?;
    conn.query_row("SELECT banned FROM devices WHERE id=?1", [id], |r| r.get::<_, i64>(0))
        .optional().map(|value| value.unwrap_or(0) != 0).map_err(|e| e.to_string())
}

pub fn is_banned(db: &Db, id: &str) -> bool {
    let conn = db.lock().unwrap();
    conn.query_row("SELECT banned FROM devices WHERE id=?1", params![id], |r| {
        r.get::<_, i64>(0)
    })
    .map(|v| v != 0)
    .unwrap_or(false)
}

pub fn set_banned(db: &Db, id: &str, banned: bool) -> Result<(), String> {
    let conn = db.lock().unwrap();
    conn.execute(
        "UPDATE devices SET banned=?2 WHERE id=?1",
        params![id, if banned { 1 } else { 0 }],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn touch(db: &Db, id: &str) {
    let conn = db.lock().unwrap();
    let _ = conn.execute(
        "UPDATE devices SET last_seen=?2, online=1 WHERE id=?1",
        params![id, now()],
    );
}

/* ---------------- 会话 ---------------- */

pub fn open_session(db: &Db, sid: u64, from: &str, to: &str, transport: &str) -> i64 {
    let conn = db.lock().unwrap();
    conn.execute(
        "INSERT INTO sessions(sid,from_id,to_id,started_at,transport) VALUES(?1,?2,?3,?4,?5)",
        params![sid as i64, from, to, now(), transport],
    )
    .ok();
    conn.last_insert_rowid()
}

/* ---------------- 流量与配额 ---------------- */

/// 中继上报的一段用量。返回扣费后的余额快照。
pub fn charge_relay(db: &Db, usage: &qzoj_proto::RelayUsage) -> Result<QuotaView, String> {
    // 必须在取 conn 锁之前读：unlimited() 内部也要 lock，
    // 持有 conn 时再调就是 std::sync::Mutex 的自死锁（不可重入）。
    let free = unlimited(db);
    let conn = db.lock().unwrap();
    let ts = now();
    let bytes = usage.bytes as i64;
    let billable = usage.kbps > qzoj_proto::FREE_BITRATE_CEILING_KBPS;

    conn.execute(
        "INSERT INTO relay_log(sid,bytes,kbps,billable,at) VALUES(?1,?2,?3,?4,?5)",
        params![usage.session as i64, bytes, usage.kbps, if billable { 1 } else { 0 }, ts],
    )
    .map_err(|e| e.to_string())?;

    // 免计费时不累加已用量：否则后台把开关一关，账上突然多出几百 GB，
    // 用户会以为被"秋后算账"。
    if billable && !free {
        // 先扣体验流量，再扣付费余额
        conn.execute(
            "UPDATE quotas SET used_bytes=used_bytes+?2, updated_at=?3 WHERE device_id=?1",
            params![usage.from, bytes, ts],
        )
        .map_err(|e| e.to_string())?;
    }
    conn.execute(
        "UPDATE sessions SET relayed_bytes=relayed_bytes+?2, avg_kbps=?3, transport='relay'
         WHERE sid=?1",
        params![usage.session as i64, bytes, usage.kbps],
    )
    .ok();

    quota_of_locked(&conn, &usage.from, free)
}

fn quota_of_locked(conn: &Connection, id: &str, global_unlimited: bool) -> Result<QuotaView, String> {

    conn.query_row(
        "SELECT used_bytes,paid_bytes,trial_granted,trial_expire,
                COALESCE(unlimited,0) FROM quotas WHERE device_id=?1",
        params![id],
        |r| {
            let used: i64 = r.get(0)?;
            let paid: i64 = r.get(1)?;
            let granted: i64 = r.get(2)?;
            let expire: i64 = r.get(3)?;
            let unl: i64 = r.get(4)?;
            Ok((used, paid, granted, expire, unl))
        },
    )
    .map(|(used, paid, granted, expire, unl)| {
        let trial_total = if granted != 0 {
            qzoj_proto::TRIAL_QUOTA_BYTES
        } else {
            0
        };
        let trial_left = (trial_total as i64 - used).max(0) as u64;
        let unlimited = global_unlimited || unl != 0;
        QuotaView {
            device_id: id.to_string(),
            trial_total,
            trial_used: used.max(0) as u64,
            trial_left,
            paid_left: paid.max(0) as u64,
            total_left: trial_left + paid.max(0) as u64,
            trial_expire: expire,
            over: !unlimited && trial_left == 0 && paid <= 0,
            unlimited,
        }
    })
    .map_err(|e| e.to_string())
}

/// 客户端查自己的用量。设备首次连接还没写入 quotas 时，返回完整的体验流量。
pub fn client_quota(db: &Db, id: &str) -> Result<QuotaView, String> {
    let free = unlimited(db);
    let conn = db.lock().map_err(|e| e.to_string())?;
    match quota_of_locked(&conn, id, free) {
        Ok(v) => Ok(v),
        Err(_) => Ok(QuotaView {
            device_id: id.to_string(),
            trial_total: qzoj_proto::TRIAL_QUOTA_BYTES,
            trial_used: 0,
            trial_left: qzoj_proto::TRIAL_QUOTA_BYTES,
            paid_left: 0,
            total_left: qzoj_proto::TRIAL_QUOTA_BYTES,
            trial_expire: 0,
            over: false,
            unlimited: free,
        }),
    }
}

/* ---------------- 后台查询 ---------------- */

pub fn stats(db: &Db) -> Stats {
    let conn = db.lock().unwrap();
    let ts = now();
    let day_ago = ts - 86400;
    let g = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> i64 {
        conn.query_row(sql, p, |r| r.get::<_, i64>(0)).unwrap_or(0)
    };

    let total_devices = g("SELECT COUNT(*) FROM devices", &[]);
    let online = g("SELECT COUNT(*) FROM devices WHERE online=1", &[]);
    let new_today = g("SELECT COUNT(*) FROM devices WHERE created_at>=?1", &[&day_ago]);
    let sessions_today = g("SELECT COUNT(*) FROM sessions WHERE started_at>=?1", &[&day_ago]);
    let relay_today = g(
        "SELECT COALESCE(SUM(bytes),0) FROM relay_log WHERE billable=1 AND at>=?1",
        &[&day_ago],
    );
    let active = g(
        "SELECT COUNT(*) FROM sessions WHERE ended_at IS NULL AND started_at>=?1",
        &[&(ts - 300)],
    );
    let revenue = g(
        "SELECT COALESCE(SUM(amount_cents),0) FROM orders WHERE status='paid'",
        &[],
    );

    // 判定 P2P 占比
    let p2p = g(
        "SELECT COUNT(*) FROM sessions WHERE transport='p2p' AND started_at>=?1",
        &[&day_ago],
    );
    let relay_cnt = g(
        "SELECT COUNT(*) FROM sessions WHERE transport='relay' AND started_at>=?1",
        &[&day_ago],
    );

    Stats {
        devices_total: total_devices,
        devices_online: online,
        devices_new_today: new_today,
        sessions_today,
        sessions_active: active,
        relay_bytes_today: relay_today.max(0) as u64,
        revenue_cents: revenue,
        p2p_sessions_today: p2p,
        relay_sessions_today: relay_cnt,
    }
}

pub fn list_devices(db: &Db, limit: i64, offset: i64, keyword: &str) -> Vec<DeviceRow> {
    let conn = db.lock().unwrap();
    let like = format!("%{keyword}%");
    let mut stmt = conn
        .prepare(
            "SELECT d.id,d.name,d.platform,d.version,d.created_at,d.last_seen,d.online,d.banned,
                    COALESCE(q.used_bytes,0), COALESCE(q.paid_bytes,0)
             FROM devices d LEFT JOIN quotas q ON q.device_id=d.id
             WHERE d.id LIKE ?1 OR d.name LIKE ?1
             ORDER BY d.last_seen DESC LIMIT ?2 OFFSET ?3",
        )
        .unwrap();
    let rows = stmt
        .query_map(params![like, limit, offset], |r| {
            Ok(DeviceRow {
                id: r.get(0)?,
                name: r.get(1)?,
                platform: r.get(2)?,
                version: r.get(3)?,
                created_at: r.get(4)?,
                last_seen: r.get(5)?,
                online: r.get::<_, i64>(6)? != 0,
                banned: r.get::<_, i64>(7)? != 0,
                used_bytes: r.get::<_, i64>(8)?.max(0) as u64,
                paid_bytes: r.get::<_, i64>(9)?.max(0) as u64,
            })
        })
        .unwrap();
    rows.flatten().collect()
}

pub fn count_devices(db: &Db, keyword: &str) -> i64 {
    let conn = db.lock().unwrap();
    let like = format!("%{keyword}%");
    conn.query_row(
        "SELECT COUNT(*) FROM devices WHERE id LIKE ?1 OR name LIKE ?1",
        params![like],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

pub fn list_sessions(db: &Db, limit: i64, offset: i64) -> Vec<SessionRow> {
    let conn = db.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT s.sid,s.from_id,s.to_id,s.started_at,s.ended_at,s.relayed_bytes,
                    s.avg_kbps,s.transport,s.result,
                    COALESCE(df.name,''), COALESCE(dt.name,'')
             FROM sessions s
             LEFT JOIN devices df ON df.id=s.from_id
             LEFT JOIN devices dt ON dt.id=s.to_id
             ORDER BY s.started_at DESC LIMIT ?1 OFFSET ?2",
        )
        .unwrap();
    let rows = stmt
        .query_map(params![limit, offset], |r: &Row| {
            Ok(SessionRow {
                sid: r.get::<_, i64>(0)? as u64,
                from_id: r.get(1)?,
                to_id: r.get(2)?,
                from_name: r.get(9)?,
                to_name: r.get(10)?,
                started_at: r.get(3)?,
                ended_at: r.get(4)?,
                relayed_bytes: r.get::<_, i64>(5)?.max(0) as u64,
                avg_kbps: r.get(6)?,
                transport: r.get(7)?,
                result: r.get(8)?,
            })
        })
        .unwrap();
    rows.flatten().collect()
}

pub fn list_orders(db: &Db, limit: i64) -> Vec<OrderRow> {
    let conn = db.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT o.id,o.device_id,o.plan,o.amount_cents,o.status,o.created_at,
                    COALESCE(p.name,o.plan), COALESCE(d.name,'')
             FROM orders o
             LEFT JOIN plans p ON p.code=o.plan
             LEFT JOIN devices d ON d.id=o.device_id
             ORDER BY o.created_at DESC LIMIT ?1",
        )
        .unwrap();
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok(OrderRow {
                id: r.get(0)?,
                device_id: r.get(1)?,
                plan: r.get(2)?,
                plan_name: r.get(6)?,
                amount_cents: r.get(3)?,
                status: r.get(4)?,
                created_at: r.get(5)?,
                device_name: r.get(7)?,
            })
        })
        .unwrap();
    rows.flatten().collect()
}

pub fn list_plans(db: &Db) -> Vec<PlanRow> {
    let conn = db.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT code,name,price_cents,months,quota_gb,note FROM plans ORDER BY price_cents")
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok(PlanRow {
                code: r.get(0)?,
                name: r.get(1)?,
                price_cents: r.get(2)?,
                months: r.get(3)?,
                quota_gb: r.get(4)?,
                note: r.get(5)?,
            })
        })
        .unwrap();
    rows.flatten().collect()
}

pub fn list_events(db: &Db, limit: i64) -> Vec<EventRow> {
    let conn = db.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT level,kind,msg,at FROM events ORDER BY at DESC LIMIT ?1")
        .unwrap();
    let rows = stmt
        .query_map(params![limit], |r| {
            Ok(EventRow {
                level: r.get(0)?,
                kind: r.get(1)?,
                msg: r.get(2)?,
                at: r.get(3)?,
            })
        })
        .unwrap();
    rows.flatten().collect()
}

/// 近 24 小时逐小时的中继流量，用于后台折线
pub fn hourly_relay(db: &Db) -> Vec<(i64, u64)> {
    let conn = db.lock().unwrap();
    let ts = now();
    let from = ts - 86400;
    let mut out = vec![0u64; 24];
    if let Ok(mut stmt) = conn.prepare(
        "SELECT (at-?1)/3600 AS h, SUM(bytes) FROM relay_log
         WHERE billable=1 AND at>=?1 GROUP BY h",
    ) {
        if let Ok(rows) = stmt.query_map(params![from], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        }) {
            for row in rows.flatten() {
                if (0..24).contains(&row.0) {
                    out[row.0 as usize] = row.1.max(0) as u64;
                }
            }
        }
    }
    out.into_iter()
        .enumerate()
        .map(|(i, v)| (from + i as i64 * 3600, v))
        .collect()
}

pub fn add_event(db: &Db, level: &str, kind: &str, msg: &str) {
    let conn = db.lock().unwrap();
    let _ = conn.execute(
        "INSERT INTO events(level,kind,msg,at) VALUES(?1,?2,?3,?4)",
        params![level, kind, msg, now()],
    );
}

/// 后台手工加流量（客服补偿）
pub fn grant_bytes(db: &Db, id: &str, bytes: i64, note: &str) -> Result<(), String> {
    let conn = db.lock().unwrap();
    conn.execute(
        "UPDATE quotas SET paid_bytes=paid_bytes+?2, updated_at=?3 WHERE device_id=?1",
        params![id, bytes, now()],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO events(level,kind,msg,at) VALUES('info','quota',?1,?2)",
        params![format!("手工发放 {:.2} GB 给 {id}：{note}", bytes as f64 / 1e9), now()],
    )
    .ok();
    Ok(())
}

/* ---------------- 迁移与全局设置 ---------------- */

/// 幂等迁移：老库直接升级，不需要手工改表。
///
/// `ALTER TABLE ADD COLUMN` 在列已存在时会报错，所以先查 `pragma_table_info`
/// 再动手——服务启动阶段不能因为"列已存在"就崩掉。
pub fn migrate_settings(db: &Db) {
    let conn = match db.lock() {
        Ok(c) => c,
        Err(_) => return,
    };
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings (
            k TEXT PRIMARY KEY,
            v TEXT NOT NULL
        );",
    )
    .ok();

    let has_unlimited: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('quotas') WHERE name='unlimited'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if has_unlimited == 0 {
        conn.execute(
            "ALTER TABLE quotas ADD COLUMN unlimited INTEGER NOT NULL DEFAULT 0",
            [],
        )
        .ok();
        crate::log::info("数据库迁移：quotas 增加 unlimited 列");
    }
}

pub fn get_setting(db: &Db, key: &str) -> Option<String> {
    let conn = db.lock().ok()?;
    conn.query_row("SELECT v FROM settings WHERE k=?1", params![key], |r| r.get(0))
        .ok()
}

pub fn set_setting(db: &Db, key: &str, val: &str) {
    if let Ok(conn) = db.lock() {
        conn.execute(
            "INSERT INTO settings(k,v) VALUES(?1,?2)
             ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            params![key, val],
        )
        .ok();
    }
}

/// 全局免计费：自建/内网部署时不想被配额卡住，打开它就行。
pub fn unlimited(db: &Db) -> bool {
    get_setting(db, "unlimited").map(|v| v == "1").unwrap_or(false)
}

pub fn set_unlimited(db: &Db, on: bool) {
    set_setting(db, "unlimited", if on { "1" } else { "0" });
    add_event(
        db,
        "info",
        "config",
        if on { "已开启无限流量（全部设备免计费）" } else { "已关闭无限流量" },
    );
}

/* ---------------- 设备详情与权益 ---------------- */

/// 单台设备的完整信息：基础资料 + 配额 + 会话统计 + 最近订单。
pub fn device_detail(db: &Db, id: &str) -> Result<serde_json::Value, String> {
    let global_free = unlimited(db);
    let conn = db.lock().map_err(|e| e.to_string())?;

    let (name, platform, version, created, seen, banned): (String, String, String, i64, i64, i64) = conn
        .query_row(
            "SELECT name,platform,version,created_at,last_seen,banned FROM devices WHERE id=?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .map_err(|_| format!("设备不存在：{id}"))?;

    let (used, paid, granted, expire, unl): (i64, i64, i64, i64, i64) = conn
        .query_row(
            "SELECT used_bytes,paid_bytes,trial_granted,trial_expire,unlimited FROM quotas WHERE device_id=?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap_or((0, 0, 0, 0, 0));

    let sessions: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE from_id=?1 OR to_id=?1",
            params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let relayed: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(relayed_bytes),0) FROM sessions WHERE from_id=?1 OR to_id=?1",
            params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let spent: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(amount_cents),0) FROM orders WHERE device_id=?1 AND status='paid'",
            params![id],
            |r| r.get(0),
        )
        .unwrap_or(0);

    Ok(serde_json::json!({
        "id": id,
        "name": name,
        "platform": platform,
        "version": version,
        "created_at": created,
        "last_seen": seen,
        "banned": banned != 0,
        "quota": {
            "trial_total": qzoj_proto::TRIAL_QUOTA_BYTES,
            "trial_used": used.max(0),
            "trial_left": (qzoj_proto::TRIAL_QUOTA_BYTES as i64 - used).max(0),
            "paid_left": paid.max(0),
            "trial_granted": granted != 0,
            "trial_expire": expire,
            "unlimited": unl != 0,
            "global_unlimited": global_free,
        },
        "sessions": sessions,
        "relayed_bytes": relayed,
        "spent_cents": spent,
    }))
}

/// 改权益。三个参数都可选，只改传了的那个。
pub fn set_device_quota(
    db: &Db,
    id: &str,
    trial_gb: Option<f64>,
    paid_gb: Option<f64>,
    unlimited: Option<bool>,
) -> Result<(), String> {
    let conn = db.lock().map_err(|e| e.to_string())?;

    // 设备不存在时先补一条，避免后台改配额时报"无此设备"
    conn.execute(
        "INSERT OR IGNORE INTO quotas(device_id,trial_granted,used_bytes,paid_bytes,trial_expire,updated_at)
         VALUES(?1,1,0,0,0,?2)",
        params![id, now()],
    )
    .map_err(|e| e.to_string())?;

    if let Some(g) = trial_gb {
        // 参数语义是"设定剩余多少"，不是"总量"。
        //
        // 因为 `TRIAL_QUOTA_BYTES` 是协议里的常量（客户端按它算百分比），
        // 库里只能存 `used_bytes`。所以要得到"剩余 g"，就得反推
        // `used = 常量 - g`，允许为负（g 大于常量时表示额外赠送）。
        // 早期写成 `used = g - 常量`，结果把 "给 20GB" 算成了"用掉 15GB"，剩余仍是 0。
        let want_left = (g * 1e9) as i64;
        let used = qzoj_proto::TRIAL_QUOTA_BYTES as i64 - want_left;
        conn.execute(
            "UPDATE quotas SET used_bytes=?2, trial_granted=1, updated_at=?3 WHERE device_id=?1",
            params![id, used, now()],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(g) = paid_gb {
        conn.execute(
            "UPDATE quotas SET paid_bytes=?2, updated_at=?3 WHERE device_id=?1",
            params![id, (g * 1e9) as i64, now()],
        )
        .map_err(|e| e.to_string())?;
    }
    if let Some(u) = unlimited {
        conn.execute(
            "UPDATE quotas SET unlimited=?2, updated_at=?3 WHERE device_id=?1",
            params![id, if u { 1 } else { 0 }, now()],
        )
        .map_err(|e| e.to_string())?;
    }

    let what = format!(
        "修改权益 {}：体验={:?}GB 付费={:?}GB 免计费={:?}",
        id, trial_gb, paid_gb, unlimited
    );
    drop(conn);
    add_event(db, "info", "quota", &what);
    Ok(())
}

#[cfg(test)]
mod registration_tests {
    use super::*;

    #[test]
    fn failed_first_registration_rolls_back_and_retry_grants_once() {
        let db = open(Path::new(":memory:"), false).unwrap();
        let hello = DeviceHello {
            id: "fixture".into(), name: "test device".into(),
            platform: "test".into(), version: "1".into(),
        };
        db.lock().unwrap().execute_batch("CREATE TRIGGER reject_quota BEFORE INSERT ON quotas
            BEGIN SELECT RAISE(ABORT, 'test quota write failure'); END;").unwrap();
        assert!(upsert_device(&db, &hello).is_err());
        {
            let conn = db.lock().unwrap();
            let devices: i64 = conn.query_row("SELECT COUNT(*) FROM devices", [], |r| r.get(0)).unwrap();
            assert_eq!(devices, 0);
            conn.execute_batch("DROP TRIGGER reject_quota").unwrap();
        }
        upsert_device(&db, &hello).unwrap();
        db.lock().unwrap().execute("UPDATE quotas SET used_bytes=42 WHERE device_id=?1", [&hello.id]).unwrap();
        upsert_device(&db, &hello).unwrap();
        let conn = db.lock().unwrap();
        let used: i64 = conn.query_row("SELECT used_bytes FROM quotas WHERE device_id=?1", [&hello.id], |r| r.get(0)).unwrap();
        let first: i64 = conn.query_row("SELECT COUNT(*) FROM events WHERE msg LIKE '新设备接入：%'", [], |r| r.get(0)).unwrap();
        let online: i64 = conn.query_row("SELECT COUNT(*) FROM events WHERE msg LIKE '% 上线（%'", [], |r| r.get(0)).unwrap();
        assert_eq!((used, first, online), (42, 1, 2));
    }
}
