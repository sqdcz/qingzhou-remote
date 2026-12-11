//! Blocking API for the native account panel. Run network operations on its worker.
use qzoj_proto::profile::NodeProfile;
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
const SYNC_SCOPE: &str = "devices:read profiles:sync";
pub const OFFICIAL_ORIGIN: &str = "https://xn--eprp19h.xn--0iv.gay";

#[derive(Deserialize)]
pub struct SyncedProfile {
    pub revision: u64,
    pub profile: Option<NodeProfile>,
}

impl SyncedProfile {
    fn validated(mut self) -> Result<Self, String> {
        if (self.revision == 0) != self.profile.is_none() {
            return Err("网关返回的节点配置版本无效".into());
        }
        self.profile = self
            .profile
            .map(|profile| profile.validated())
            .transpose()?;
        Ok(self)
    }
}

pub enum ProfileSave {
    Saved(SyncedProfile),
    Conflict,
}

#[derive(Deserialize)]
pub struct AccountSession {
    pub id: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub current: bool,
    pub scope: String,
}

#[derive(Clone)]
pub struct Challenge {
    pub user_code: String,
    pub verification_url: String,
    device_code: String,
    deadline: Instant,
    interval: Duration,
    requests_sync: bool,
    origin: String,
}
#[derive(Clone)]
pub struct EmailChallenge {
    challenge: String,
    deadline: Instant,
    origin: String,
}

impl EmailChallenge {
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
}

#[derive(Deserialize)]
struct Grant {
    access_token: String,
    token_type: String,
    scope: String,
    #[serde(default)]
    expires_in: u64,
}

impl Grant {
    fn valid_bearer(&self) -> bool {
        self.token_type.eq_ignore_ascii_case("bearer") && valid_token(&self.access_token)
    }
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
fn email_login_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::Status(404 | 405 | 501, _) => {
            "此网关未提供客户端邮箱登录。可使用浏览器登录（兼容）。".into()
        }
        ureq::Error::Status(400, resp) => {
            if response::<Value>(resp).is_ok_and(|body| body["error"] == "invalid_email") {
                "请输入有效的邮箱地址".into()
            } else {
                "账号网关返回 HTTP 400".into()
            }
        }
        ureq::Error::Status(429, _) => "邮件登录请求过于频繁，请稍后再试".into(),
        ureq::Error::Status(503, _) => "邮件服务暂不可用。可稍后重试或使用浏览器登录（兼容）。".into(),
        err => http_error(err),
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
    pub fn request_email(&self, email: &str) -> Result<EmailChallenge, String> {
        #[derive(Deserialize)]
        struct Start {
            challenge: String,
            expires_in: u64,
        }
        let email = email.trim();
        if !email.contains('@') || email.chars().any(char::is_whitespace) {
            return Err("请输入有效的邮箱地址".into());
        }
        let start: Start = response(
            self.post("/account/login/email/request", json!({"email": email}), None)
                .map_err(email_login_error)?,
        )?;
        if start.challenge.trim().is_empty() || start.expires_in == 0 {
            return Err("网关返回的邮件登录请求无效".into());
        }
        let deadline = Instant::now()
            .checked_add(Duration::from_secs(start.expires_in))
            .ok_or("验证码有效期无效")?;
        Ok(EmailChallenge {
            challenge: start.challenge,
            deadline,
            origin: self.origin.clone(),
        })
    }

    pub fn verify_email(&self, pending: &EmailChallenge, code: &str) -> Result<(), String> {
        if pending.origin != self.origin {
            return Err("账号网关已改变".into());
        }
        if pending.remaining().is_zero() {
            return Err("邮件验证码已过期，请重新发送".into());
        }
        let code = code.trim();
        if code.is_empty() {
            return Err("请输入邮件验证码".into());
        }
        let grant: Grant = match self.post(
            "/account/login/email/verify",
            json!({"challenge": pending.challenge, "code": code}),
            None,
        ) {
            Ok(resp) => response(resp)?,
            Err(ureq::Error::Status(400 | 401 | 410, _)) => {
                return Err("邮件验证码不正确或已失效，请核对或重新发送".into());
            }
            Err(err) => return Err(email_login_error(err)),
        };
        if !grant.valid_bearer() {
            return Err("网关授权响应无效".into());
        }
        let result = if grant.scope != SYNC_SCOPE || grant.expires_in == 0 {
            Err("网关授权响应无效".into())
        } else {
            self.save(&grant.access_token)
        };
        if result.is_err() {
            let _ = self.post("/account/logout", json!({}), Some(&grant.access_token));
        }
        result
    }

    fn challenge(&self, scope: &str) -> Result<Challenge, String> {
        #[derive(Deserialize)]
        struct Start {
            user_code: String,
            device_code: String,
            verification_uri: String,
            interval: u64,
            expires_in: u64,
        }
        let body = if scope == "devices:read" {
            json!({})
        } else {
            json!({"scope": scope})
        };
        let r: Start = response(
            self.post("/account/device/start", body, None)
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
            requests_sync: scope == SYNC_SCOPE,
            interval: Duration::from_secs(r.interval.max(1)),
            deadline,
        })
    }
    pub fn start(&self, sync: bool) -> Result<Challenge, String> {
        let scope = if sync { SYNC_SCOPE } else { "devices:read" };
        let c = self.challenge(scope)?;
        webbrowser::open(&c.verification_url).map_err(|_| "无法打开系统默认浏览器")?;
        Ok(c)
    }
    pub fn wait(&self, c: &Challenge, cancel: &AtomicBool) -> Result<(), String> {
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
                    if !grant.valid_bearer()
                        || !(grant.scope == "devices:read"
                            || (c.requests_sync && grant.scope == SYNC_SCOPE))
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
        let result = self
            .http
            .get(&format!("{}{path}", self.origin))
            .set("Authorization", &format!("Bearer {token}"))
            .call();
        match (path, result) {
            ("/account/profile" | "/account/sessions", Err(ureq::Error::Status(404 | 405, _))) => {
                Err("当前网关版本未提供此功能，请联系管理员升级".into())
            }
            (_, result) => self.authorized_response(result, &token),
        }
    }

    fn authorized_response<T: DeserializeOwned>(
        &self,
        result: Result<ureq::Response, ureq::Error>,
        token: &str,
    ) -> Result<T, String> {
        match result {
            Ok(resp) => response(resp),
            Err(ureq::Error::Status(401, _)) => {
                self.delete_if_current(token)?;
                Err("授权已失效，请重新登录".into())
            }
            Err(ureq::Error::Status(403, resp)) => {
                if response::<Value>(resp).is_ok_and(|body| body["error"] == "insufficient_scope") {
                    return Err(
                        "当前授权仅可读取设备。请退出后重新登录，并授权节点同步和会话管理。".into(),
                    );
                }
                Err("账号网关返回 HTTP 403".into())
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
    pub fn profile(&self) -> Result<SyncedProfile, String> {
        self.get::<SyncedProfile>("/account/profile")?.validated()
    }
    pub fn save_profile(
        &self,
        base_revision: u64,
        profile: &NodeProfile,
    ) -> Result<ProfileSave, String> {
        let profile = profile.validated()?;
        let token = self.token()?.ok_or("请先登录轻舟账号")?;
        let result = self.post(
            "/account/profile",
            json!({"base_revision": base_revision, "profile": profile}),
            Some(&token),
        );
        match result {
            Err(ureq::Error::Status(409, reply)) => {
                let reply: Value = response(reply)?;
                if reply["error"] == "revision_conflict" && reply["revision"].as_u64().is_some() {
                    return Ok(ProfileSave::Conflict);
                }
                Err("网关返回的冲突信息无效".into())
            }
            other => {
                let saved = self
                    .authorized_response::<SyncedProfile>(other, &token)?
                    .validated()?;
                if base_revision.checked_add(1) != Some(saved.revision)
                    || saved.profile.as_ref() != Some(&profile)
                {
                    return Err("网关未确认保存所上传的节点配置".into());
                }
                Ok(ProfileSave::Saved(saved))
            }
        }
    }
    pub fn sessions(&self) -> Result<Vec<AccountSession>, String> {
        #[derive(Deserialize)]
        struct Sessions {
            sessions: Vec<AccountSession>,
        }
        Ok(self.get::<Sessions>("/account/sessions")?.sessions)
    }
    pub fn revoke(&self, session_id: &str) -> Result<(), String> {
        let token = self.token()?.ok_or("请先登录轻舟账号")?;
        let result = self.post(
            "/account/sessions/revoke",
            json!({"session_id": session_id}),
            Some(&token),
        );
        if matches!(result, Err(ureq::Error::Status(404, _))) {
            return Err("会话不存在或已撤销，请刷新会话列表".into());
        }
        let reply: Value = self.authorized_response(result, &token)?;
        if reply["ok"] != true {
            return Err("网关未确认撤销会话".into());
        }
        Ok(())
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
            self.delete_if_current(&token)?;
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
    fn delete_if_current(&self, token: &str) -> Result<(), String> {
        if self.token()?.as_deref() != Some(token) {
            return Ok(());
        }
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

    #[test]
    fn profile_revision_and_session_revocation_use_saved_credential() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = AccountClient::new(&origin).unwrap();
        const TOKEN: &str = "qingzhou-test-sync-token";
        const READ_TOKEN: &str = "qingzhou-test-read-token";
        const OTHER: &str = "bc181f68911f38f0879b29757d240130";
        assert!(!client.has_token().unwrap());
        struct TestCredential<'a>(&'a AccountClient);
        impl Drop for TestCredential<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete_if_current(TOKEN);
                let _ = self.0.delete_if_current(READ_TOKEN);
            }
        }
        let _cleanup = TestCredential(&client);
        let profile = NodeProfile::validated(&NodeProfile {
            name: "测试同步".into(),
            version: qzoj_proto::profile::PROFILE_VERSION,
            signals: vec!["b.example.com:21116".into(), "a.example.com:21116".into()],
            relays: vec!["relay.example.com:21117".into()],
            sunshine_hosts: vec!["game.example.com:47989".into()],
            policy: qzoj_proto::profile::SelectionPolicy::ForcedRelay {
                address: "relay.example.com:21117".into(),
            },
        })
        .unwrap();
        let wire_profile = serde_json::to_value(&profile).unwrap();
        let requests = [
            (
                "GET /account/sessions",
                None,
                "403 Forbidden",
                json!({"error":"insufficient_scope"}),
            ),
            (
                "POST /account/sessions/revoke",
                Some(json!({"session_id":OTHER})),
                "403 Forbidden",
                json!({"error":"insufficient_scope"}),
            ),
            (
                "POST /account/logout",
                Some(json!({})),
                "200 OK",
                json!({"ok":true}),
            ),
            (
                "GET /account/profile",
                None,
                "200 OK",
                json!({"revision":0,"profile":null}),
            ),
            (
                "POST /account/profile",
                Some(json!({"base_revision":0,"profile":wire_profile})),
                "200 OK",
                json!({"revision":1,"profile":wire_profile}),
            ),
            (
                "POST /account/profile",
                Some(json!({"base_revision":0,"profile":wire_profile})),
                "409 Conflict",
                json!({"error":"revision_conflict","revision":1}),
            ),
            (
                "GET /account/sessions",
                None,
                "200 OK",
                json!({"sessions":[
                    { "id":"ae181f68911f38f0879b29757d240130", "current":true, "created_at":100,
                      "expires_at":86500, "scope":SYNC_SCOPE },
                    { "id":OTHER, "current":false, "created_at":200,
                      "expires_at":86600, "scope":"devices:read" }
                ]}),
            ),
            (
                "POST /account/sessions/revoke",
                Some(json!({"session_id":OTHER})),
                "200 OK",
                json!({"ok":true}),
            ),
            (
                "POST /account/logout",
                Some(json!({})),
                "200 OK",
                json!({"ok":true}),
            ),
        ];
        let host = thread::spawn(move || {
            for (index, (request, body, status, reply)) in requests.into_iter().enumerate() {
                let token = if index < 3 { READ_TOKEN } else { TOKEN };
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), format!("{request} HTTP/1.1"));
                let mut auth = false;
                let mut content_length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    let (name, value) = line.split_once(':').unwrap();
                    if name.eq_ignore_ascii_case("authorization") {
                        auth = value.trim() == format!("Bearer {token}");
                    } else if name.eq_ignore_ascii_case("content-length") {
                        content_length = value.trim().parse().unwrap();
                    }
                }
                assert!(auth);
                if let Some(body) = body {
                    let mut data = vec![0; content_length];
                    reader.read_exact(&mut data).unwrap();
                    assert_eq!(serde_json::from_slice::<Value>(&data).unwrap(), body);
                } else {
                    assert_eq!(content_length, 0);
                }
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });
        client.save(READ_TOKEN).unwrap();
        assert!(client.sessions().err().unwrap().contains("重新登录"));
        assert!(client.revoke(OTHER).unwrap_err().contains("重新登录"));
        assert!(client.has_token().unwrap());
        client.logout().unwrap();
        assert!(!client.has_token().unwrap());

        client.save(TOKEN).unwrap();
        let empty = client.profile().unwrap();
        assert_eq!(empty.revision, 0);
        assert!(empty.profile.is_none());
        let ProfileSave::Saved(saved) = client.save_profile(0, &profile).unwrap() else {
            panic!("expected an updated profile");
        };
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.profile.as_ref(), Some(&profile));
        assert!(matches!(
            client.save_profile(0, &profile).unwrap(),
            ProfileSave::Conflict
        ));
        let sessions = client.sessions().unwrap();
        assert!(sessions[0].current);
        assert!(!sessions[1].current);
        client.revoke(&sessions[1].id).unwrap();
        assert!(client.has_token().unwrap());
        client.logout().unwrap();
        assert!(!client.has_token().unwrap());
        host.join().unwrap();
    }

    #[test]
    fn email_login_verifies_sync_scope_and_restores_saved_credential() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{Ipv4Addr, TcpListener};

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let client = AccountClient::new(&origin).unwrap();
        const TOKEN: &str = "qingzhou-test-direct-email-token";
        const WRONG_SCOPE_TOKEN: &str = "qingzhou-test-direct-email-wrong-scope";
        struct TestCredential<'a>(&'a AccountClient);
        impl Drop for TestCredential<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete_if_current(TOKEN);
            }
        }
        let _cleanup = TestCredential(&client);
        let grant = |access_token, scope| {
            json!({"access_token":access_token,"token_type":"Bearer","expires_in":3600,"scope":scope})
        };
        let requests = [
            (
                "/account/login/email/request",
                json!({"email":"tester@example.org"}),
                None,
                "200 OK",
                json!({"challenge":"challenge-1","expires_in":120}),
            ),
            (
                "/account/login/email/verify",
                json!({"challenge":"challenge-1","code":"001000"}),
                None,
                "400 Bad Request",
                json!({"error":"invalid_email_code"}),
            ),
            (
                "/account/login/email/verify",
                json!({"challenge":"challenge-1","code":"001234"}),
                None,
                "200 OK",
                grant(WRONG_SCOPE_TOKEN, "devices:read"),
            ),
            (
                "/account/logout",
                json!({}),
                Some(WRONG_SCOPE_TOKEN),
                "200 OK",
                json!({"ok":true}),
            ),
            (
                "/account/login/email/request",
                json!({"email":"tester@example.org"}),
                None,
                "200 OK",
                json!({"challenge":"challenge-2","expires_in":120}),
            ),
            (
                "/account/login/email/verify",
                json!({"challenge":"challenge-2","code":"004321"}),
                None,
                "200 OK",
                grant(TOKEN, SYNC_SCOPE),
            ),
            (
                "/account/logout",
                json!({}),
                Some(TOKEN),
                "200 OK",
                json!({"ok":true}),
            ),
        ];
        let host = thread::spawn(move || {
            for (path, body, token, status, reply) in requests {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), format!("POST {path} HTTP/1.1"));
                let mut authorization = None;
                let mut content_length = 0;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    let (name, value) = line.split_once(':').unwrap();
                    if name.eq_ignore_ascii_case("authorization") {
                        authorization = Some(value.trim().to_owned());
                    } else if name.eq_ignore_ascii_case("content-length") {
                        content_length = value.trim().parse().unwrap();
                    }
                }
                assert_eq!(authorization, token.map(|token| format!("Bearer {token}")));
                let mut data = vec![0; content_length];
                reader.read_exact(&mut data).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&data).unwrap(), body);
                let reply = reply.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
            }
        });

        let challenge = client.request_email(" tester@example.org ").unwrap();
        assert!(!challenge.remaining().is_zero());
        let other_gateway = AccountClient::new(OFFICIAL_ORIGIN).unwrap();
        assert_eq!(
            other_gateway.verify_email(&challenge, "001234").unwrap_err(),
            "账号网关已改变"
        );
        let expired = EmailChallenge { deadline: Instant::now(), ..challenge.clone() };
        assert!(client.verify_email(&expired, "001234").unwrap_err().contains("已过期"));
        assert!(client.verify_email(&challenge, "001000").unwrap_err().contains("验证码不正确"));
        assert!(client.verify_email(&challenge, "001234").is_err());
        assert!(!client.has_token().unwrap());

        let challenge = client.request_email("tester@example.org").unwrap();
        client.verify_email(&challenge, " 004321 ").unwrap();
        let restored = AccountClient::new(&origin).unwrap();
        assert_eq!(restored.token().unwrap().as_deref(), Some(TOKEN));
        restored.logout().unwrap();
        assert!(!client.has_token().unwrap());
        host.join().unwrap();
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
                c.start(false).unwrap()
            } else {
                c.challenge("devices:read").unwrap()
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
        let pending = c.challenge("devices:read").unwrap();
        cancel.store(true, Ordering::Release);
        assert_eq!(c.wait(&pending, &cancel).unwrap_err(), "已取消授权");
        assert!(!c.has_token().unwrap());
    }
}
