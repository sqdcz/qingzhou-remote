//! Blocking API for the native account panel. Run network operations on its worker.
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{
    io::Read,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use url::{Host, Url};
use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};

#[derive(Clone, Deserialize)]
pub struct DeviceList {
    pub account: String,
    pub devices: Vec<Device>,
}
#[derive(Clone, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
    pub last_seen: i64,
}
#[derive(Clone, Deserialize)]
pub struct TailscaleList {
    pub configured: bool,
    pub devices: Vec<TailscaleDevice>,
}
#[derive(Clone, Deserialize)]
pub struct TailscaleDevice {
    pub id: String,
    pub name: String,
    pub addresses: Vec<String>,
    pub os: String,
}
#[derive(Clone)]
pub struct Challenge {
    pub user_code: String,
    pub verification_url: String,
    device_code: String,
    deadline: Instant,
    interval: Duration,
    origin: String,
}
#[derive(Clone)]
pub struct AccountClient {
    origin: String,
    target: Vec<u16>,
    http: ureq::Agent,
}

fn response<T: DeserializeOwned>(resp: ureq::Response) -> Result<T, String> {
    if (300..400).contains(&resp.status()) {
        return Err("账号网关不允许重定向".into());
    }
    // Include the limit in validation so truncated JSON with trailing bytes cannot pass.
    const MAX: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取网关响应")?;
    if bytes.len() as u64 > MAX {
        return Err("网关响应过大".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "网关返回的数据格式无效".into())
}
fn http_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(status, _) => format!("账号网关返回 HTTP {status}"),
        _ => "无法连接账号网关，请检查地址和网络".into(),
    }
}
impl AccountClient {
    pub fn new(origin: &str) -> Result<Self, String> {
        let url = Url::parse(origin.trim()).map_err(|_| "请输入完整的账号网关地址")?;
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain("localhost")) => true,
            _ => false,
        };
        if !(url.scheme() == "https" || (local && url.scheme() == "http"))
            || url.host().is_none()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("请输入 HTTPS 网关源地址（本机回环允许 HTTP）".into());
        }
        let origin = url.origin().ascii_serialization();
        let target = format!("QingzhouRemote/account/{origin}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        Ok(Self {
            origin,
            target,
            http: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(12))
                .build(),
        })
    }
    fn post(
        &self,
        path: &str,
        body: Value,
        token: Option<&str>,
    ) -> Result<ureq::Response, ureq::Error> {
        let mut req = self
            .http
            .post(&format!("{}{path}", self.origin))
            .set("Content-Type", "application/json");
        if let Some(token) = token {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        req.send_string(&body.to_string())
    }
    fn challenge(&self) -> Result<Challenge, String> {
        #[derive(Deserialize)]
        struct Start {
            user_code: String,
            device_code: String,
            verification_uri: String,
            interval: u64,
            expires_in: u64,
        }
        let r: Start = response(
            self.post("/account/device/start", json!({}), None)
                .map_err(http_error)?,
        )?;
        let url = Url::parse(&self.origin)
            .unwrap()
            .join(&r.verification_uri)
            .map_err(|_| "无效的浏览器授权地址")?;
        if url.origin().ascii_serialization() != self.origin
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/account/activate"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("网关返回了无效的授权页面".into());
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(r.expires_in))
            .ok_or("授权期限无效")?;
        Ok(Challenge {
            user_code: r.user_code,
            device_code: r.device_code,
            verification_url: url.into(),
            origin: self.origin.clone(),
            interval: Duration::from_secs(r.interval.max(1)),
            deadline,
        })
    }
    pub fn start(&self) -> Result<Challenge, String> {
        let c = self.challenge()?;
        webbrowser::open(&c.verification_url).map_err(|_| "无法打开系统默认浏览器")?;
        Ok(c)
    }
    pub fn wait(&self, c: &Challenge, cancel: &AtomicBool) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Grant {
            access_token: String,
            token_type: String,
            scope: String,
        }
        if c.origin != self.origin {
            return Err("账号网关已改变".into());
        }
        let mut interval = c.interval;
        loop {
            let until = Instant::now()
                .checked_add(interval)
                .unwrap_or(c.deadline)
                .min(c.deadline);
            while Instant::now() < until && !cancel.load(Ordering::Acquire) {
                thread::sleep((until - Instant::now()).min(Duration::from_millis(100)));
            }
            if cancel.load(Ordering::Acquire) {
                return Err("已取消授权".into());
            }
            if Instant::now() >= c.deadline {
                return Err("授权码已到期".into());
            }
            match self.post(
                "/account/device/token",
                json!({"device_code":c.device_code}),
                None,
            ) {
                Ok(resp) => {
                    let grant: Grant = response(resp)?;
                    if !grant.token_type.eq_ignore_ascii_case("bearer")
                        || grant.scope != "devices:read"
                        || !valid_token(&grant.access_token)
                    {
                        return Err("网关授权响应无效".into());
                    }
                    let result = if cancel.load(Ordering::Acquire) {
                        Err("已取消授权".into())
                    } else if Instant::now() >= c.deadline {
                        Err("授权码已到期".into())
                    } else {
                        self.save(&grant.access_token)
                    };
                    if result.is_err() {
                        let _ = self.post("/account/logout", json!({}), Some(&grant.access_token));
                    }
                    return result;
                }
                Err(ureq::Error::Status(400, resp)) => {
                    let error: Value = response(resp)?;
                    match error["error"].as_str() {
                        Some("authorization_pending") => (),
                        Some("slow_down") => {
                            interval = interval.saturating_add(Duration::from_secs(5))
                        }
                        Some("access_denied") => return Err("浏览器已拒绝授权".into()),
                        Some("invalid_grant" | "expired_token") => {
                            return Err("授权码已到期或失效".into())
                        }
                        _ => return Err("网关未接受授权请求".into()),
                    }
                }
                Err(err) => return Err(http_error(err)),
            }
        }
    }
    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let token = self.token()?.ok_or("请先登录轻舟账号")?;
        match self
            .http
            .get(&format!("{}{path}", self.origin))
            .set("Authorization", &format!("Bearer {token}"))
            .call()
        {
            Ok(resp) => response(resp),
            Err(ureq::Error::Status(401, _)) => {
                self.delete()?;
                Err("授权已失效，请重新登录".into())
            }
            Err(err) => Err(http_error(err)),
        }
    }
    pub fn devices(&self) -> Result<DeviceList, String> {
        self.get("/account/devices")
    }
    pub fn tailscale_devices(&self) -> Result<TailscaleList, String> {
        self.get("/account/tailscale/devices")
    }
    pub fn logout(&self) -> Result<(), String> {
        if let Some(token) = self.token()? {
            match self.post("/account/logout", json!({}), Some(&token)) {
                Ok(resp) if resp.status() == 200 => {
                    let reply: Value = response(resp)?;
                    if reply["ok"] != true {
                        return Err("网关未确认解绑".into());
                    }
                }
                Err(ureq::Error::Status(401, _)) => (),
                Err(err) => return Err(http_error(err)),
                _ => return Err("网关未确认解绑".into()),
            }
            self.delete()?;
        }
        Ok(())
    }
    pub fn has_token(&self) -> Result<bool, String> {
        Ok(self.token()?.is_some())
    }
    fn token(&self) -> Result<Option<String>, String> {
        let mut cred = ptr::null_mut();
        unsafe {
            if CredReadW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 {
                let err = std::io::Error::last_os_error();
                return if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                    Ok(None)
                } else {
                    Err(format!("读取 Windows 凭据失败：{err}"))
                };
            }
            let c = &*cred;
            let token = if c.CredentialBlob.is_null()
                || c.CredentialBlobSize > CRED_MAX_CREDENTIAL_BLOB_SIZE
            {
                None
            } else {
                std::str::from_utf8(std::slice::from_raw_parts(
                    c.CredentialBlob,
                    c.CredentialBlobSize as usize,
                ))
                .ok()
                .filter(|s| valid_token(s))
                .map(str::to_owned)
            };
            CredFree(cred.cast());
            token
                .map(Some)
                .ok_or_else(|| "Windows 账号凭据内容无效".into())
        }
    }
    fn save(&self, token: &str) -> Result<(), String> {
        unsafe {
            let mut cred: CREDENTIALW = std::mem::zeroed();
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = self.target.as_ptr().cast_mut();
            cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
            cred.CredentialBlob = token.as_ptr().cast_mut();
            cred.CredentialBlobSize = token.len() as u32;
            if CredWriteW(&cred, 0) == 0 {
                return Err(format!(
                    "写入 Windows 凭据失败：{}",
                    std::io::Error::last_os_error()
                ));
            }
        }
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        if unsafe { CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                return Err(format!("删除 Windows 凭据失败：{err}"));
            }
        }
        Ok(())
    }
}
fn valid_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        && s.bytes().all(|c| c.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_origin_policy() {
        for origin in [
            "http://127.0.0.1:18100",
            "http://[::1]",
            "https://example.org/",
        ] {
            assert!(AccountClient::new(origin).is_ok());
        }
        for origin in [
            "http://example.org",
            "http://127.0.0.1.example.org",
            "https://name:pass@example.org",
            "https://example.org/account",
            "https://example.org/?secret=1",
            "file:///account",
        ] {
            assert!(AccountClient::new(origin).is_err());
        }
    }

    // This test requires an isolated gateway and a browser operator. The operator
    // approves, denies, expires a pending grant, then approves and expires a read session.
    #[test]
    #[ignore = "requires a running self-hosted loopback gateway and browser decisions"]
    fn live_loopback_authorization() {
        let origin = std::env::var("QZ_TEST_ACCOUNT_ORIGIN").unwrap();
        let account = std::env::var("QZ_TEST_ACCOUNT_NAME").unwrap();
        let c = AccountClient::new(&origin).unwrap();
        assert!(c.origin.starts_with("http://127.0.0.1:"));
        assert!(!c.has_token().unwrap(), "test needs a fresh gateway origin");
        let cancel = AtomicBool::new(false);
        for decision in ["approve", "deny", "expire", "session_expiry"] {
            let challenge = if decision == "approve" {
                c.start().unwrap()
            } else {
                c.challenge().unwrap()
            };
            println!(
                "LIVE {decision} {} {}",
                challenge.user_code, challenge.verification_url
            );
            let result = c.wait(&challenge, &cancel);
            match decision {
                "approve" => {
                    result.unwrap();
                    let restored = AccountClient::new(&origin).unwrap();
                    let token = restored.token().unwrap().unwrap();
                    let list = restored.devices().unwrap();
                    assert_eq!(list.account, account);
                    if let Ok(id) = std::env::var("QZ_TEST_ACCOUNT_DEVICE") {
                        assert_eq!(list.devices.len(), 1);
                        assert_eq!(list.devices[0].id, id);
                    }
                    if std::env::var_os("QZ_TEST_UNCONFIGURED_TAILSCALE").is_some() {
                        let source = restored.tailscale_devices().unwrap();
                        assert!(!source.configured);
                        assert!(source.devices.is_empty());
                    }
                    restored.logout().unwrap();
                    assert!(!c.has_token().unwrap());
                    assert!(matches!(
                        c.http
                            .get(&format!("{origin}/account/devices"))
                            .set("Authorization", &format!("Bearer {token}"))
                            .call(),
                        Err(ureq::Error::Status(401, _))
                    ));
                }
                "session_expiry" => {
                    result.unwrap();
                    println!("LIVE expire_session");
                    let limit = Instant::now() + Duration::from_secs(20);
                    loop {
                        match c.devices() {
                            Ok(_) if Instant::now() < limit => {
                                thread::sleep(Duration::from_millis(200))
                            }
                            Err(message) => {
                                assert_eq!(message, "授权已失效，请重新登录");
                                break;
                            }
                            Ok(_) => panic!("operator did not expire the read session"),
                        }
                    }
                    assert!(!c.has_token().unwrap());
                }
                "deny" => assert_eq!(result.unwrap_err(), "浏览器已拒绝授权"),
                _ => assert_eq!(result.unwrap_err(), "授权码已到期或失效"),
            }
        }
        let pending = c.challenge().unwrap();
        cancel.store(true, Ordering::Release);
        assert_eq!(c.wait(&pending, &cancel).unwrap_err(), "已取消授权");
        assert!(!c.has_token().unwrap());
    }
}
