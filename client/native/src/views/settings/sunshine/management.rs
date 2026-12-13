//! Native management for our own portable host. No URLs, proxy settings or
//! trust anchors come from the remote peer. Never display or log raw responses.
use super::vault::Vault;
use base64::{engine::general_purpose::STANDARD, Engine};
use egui::Ui;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, sync::Arc, time::Duration};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug)]
struct Pin(CertificateDer<'static>);

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        server: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        // Sunshine issues its own certificate. Require the exact local identity
        // and proof of possession via the rustls signature checks below.
        if cert == &self.0 && server.to_str() == "127.0.0.1" {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            msg,
            cert,
            sig,
            &ring::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            msg,
            cert,
            sig,
            &ring::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(super) fn certificate(directory: &Path) -> Option<CertificateDer<'static>> {
    use std::os::windows::fs::MetadataExt;
    let mut path = directory.to_owned();
    for part in ["config", "credentials", "cacert.pem"] {
        path.push(part);
        let metadata = fs::symlink_metadata(&path).ok()?;
        if metadata.file_attributes() & 0x400 != 0 {
            return None;
        } // reparse point
    }
    let file = fs::File::open(path).ok()?;
    let mut pem = Vec::new();
    file.take(16385).read_to_end(&mut pem).ok()?;
    if pem.len() > 16384 {
        return None;
    }
    CertificateDer::from_pem_slice(&pem).ok()
}

#[derive(Deserialize, Clone)]
pub(super) struct Device {
    pub id: String,
    pub name: String,
    pub address: String,
}

impl Drop for Device {
    fn drop(&mut self) {
        self.name.zeroize();
        self.id.zeroize();
    }
}

enum Action {
    Create,
    List,
    Pair(Device),
    AutoList,
    AutoPair(Device),
    Cancel(Device),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    new_username: &'a str,
    new_password: &'a str,
    confirm_new_password: &'a str,
}

#[derive(Serialize)]
struct Approval<'a> {
    pairing_id: &'a str,
    name: &'a str,
    pin: &'a str,
}

#[derive(Serialize)]
struct Cancellation<'a> {
    pairing_id: &'a str,
}

#[derive(Deserialize)]
struct Response {
    status: Option<bool>,
    pairings: Option<Vec<Device>>,
}

struct Outcome {
    message: &'static str,
    devices: Vec<Device>,
}

#[derive(Default)]
struct Input {
    username: String,
    password: Zeroizing<String>,
    confirm: Zeroizing<String>,
    pin: Zeroizing<String>,
}

const LOCAL_USER: &str = "qingzhou";

fn fresh_account(status: u16, location: Option<&str>) -> Result<bool, String> {
    match (status, location) {
        (200, None) => Ok(true),
        (307, Some("/")) => Ok(false),
        _ => Err("无法确认本机账号状态，未更改账号。".into()),
    }
}

fn initialize(port: u16, cert: CertificateDer<'static>, vault: &Vault) -> Result<bool, String> {
    let client = agent(cert.clone())?;
    let welcome = client
        .get(&format!("https://127.0.0.1:{port}/welcome"))
        .timeout(Duration::from_secs(4))
        .call()
        .map_err(|_| "无法验证本机管理服务，请重试。")?;
    // The pinned version redirects /welcome to / exactly when a user exists.
    // A missing local secret never justifies changing an existing account.
    let fresh = fresh_account(welcome.status(), welcome.header("Location"))?;
    let stored = vault.load()?;
    if !fresh {
        return Ok(stored.is_some());
    }
    let password = match stored {
        Some(secret) => secret,
        None => vault.generate()?,
    };
    // No Authorization or current credentials: the server also rejects a racing creation.
    execute(
        port,
        cert,
        Action::Create,
        Input {
            username: LOCAL_USER.into(),
            confirm: password.clone(),
            password,
            ..Input::default()
        },
    )?;
    Ok(true)
}

fn begin(port: u16, cert: CertificateDer<'static>, vault: Vault) -> super::Job<bool> {
    let job = Arc::new(std::sync::OnceLock::new());
    let output = job.clone();
    if std::thread::Builder::new()
        .name("sunshine-account".into())
        .spawn(move || {
            let _ = output.set(initialize(port, cert, &vault));
        })
        .is_err()
    {
        let _ = job.set(Err("无法初始化本机管理。".into()));
    }
    job
}

fn agent(cert: CertificateDer<'static>) -> Result<ureq::Agent, String> {
    let config = ClientConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| "无法初始化 TLS")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pin(cert)))
        .with_no_client_auth();
    let agent = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .https_only(true)
        .redirects(0)
        .timeout(Duration::from_secs(20))
        .tls_config(Arc::new(config))
        .build();
    Ok(agent)
}

fn execute(
    port: u16,
    cert: CertificateDer<'static>,
    action: Action,
    input: Input,
) -> Result<Outcome, String> {
    execute_with_timeout(port, cert, action, input, Duration::from_secs(20))
}

fn execute_with_timeout(
    port: u16,
    cert: CertificateDer<'static>,
    action: Action,
    input: Input,
    timeout: Duration,
) -> Result<Outcome, String> {
    let agent = agent(cert)?;
    let url = format!("https://127.0.0.1:{port}/api");
    let username = input.username.trim();
    let password = input.password.as_str();
    let payload = |data| Zeroizing::new(data);
    let result = if matches!(action, Action::Create) {
        let body = payload(
            serde_json::to_vec(&Account {
                new_username: username,
                new_password: password,
                confirm_new_password: &input.confirm,
            })
            .map_err(|_| "账号格式错误")?,
        );
        agent
            .post(&format!("{url}/password"))
            .set("Content-Type", "application/json")
            .send_bytes(&body)
    } else {
        let plain = Zeroizing::new(format!("{username}:{password}"));
        let mut auth = Zeroizing::new(String::from("Basic "));
        STANDARD.encode_string(plain.as_bytes(), &mut auth);
        let target = format!("{url}/pin");
        if let Action::Pair(device) | Action::AutoPair(device) = &action {
            let name = if matches!(action, Action::AutoPair(_)) {
                "轻舟客户端"
            } else {
                &device.name
            };
            let body = payload(
                serde_json::to_vec(&Approval {
                    pairing_id: &device.id,
                    name,
                    pin: &input.pin,
                })
                .map_err(|_| "请求格式错误")?,
            );
            agent
                .post(&target)
                .set("Authorization", &auth)
                .set("Content-Type", "application/json")
                .timeout(timeout)
                .send_bytes(&body)
        } else if let Action::Cancel(device) = &action {
            let body = payload(
                serde_json::to_vec(&Cancellation {
                    pairing_id: &device.id,
                })
                .map_err(|_| "请求格式错误。")?,
            );
            agent
                .delete(&target)
                .set("Authorization", &auth)
                .set("Content-Type", "application/json")
                .timeout(timeout)
                .send_bytes(&body)
        } else {
            agent
                .get(&target)
                .set("Authorization", &auth)
                .timeout(timeout)
                .call()
        }
    };
    let response = result.map_err(|error| match error {
        ureq::Error::Status(401 | 403, _) => "请检查本机管理员账号及密码。已有账号不能重复创建。",
        ureq::Error::Status(_, _) => "本机服务拒绝请求，请检查输入或刷新设备列表。",
        _ => "无法验证或连接本机管理服务，请检查共享服务及证书。",
    })?;
    if response.status() != 200 {
        return Err("本机管理服务返回异常状态。".into());
    }
    let data: Response = serde_json::from_reader(response.into_reader().take(65536))
        .map_err(|_| "无法解析本机管理响应。")?;
    let mut devices = Vec::new();
    let message = match action {
        Action::List => {
            devices = data.pairings.ok_or("无法读取待配对列表。")?;
            devices.retain(|device| {
                valid_device(device) && !super::pairing_match::reserved_name(&device.name)
            });
            if devices.is_empty() {
                "暂无待配对设备。"
            } else {
                "请核对设备及地址，选择设备并输入对方显示的 PIN 后确认。"
            }
        }
        Action::Create if data.status == Some(true) => {
            "管理员创建成功，请使用新账号查看待配对设备。"
        }
        Action::Pair(_) if data.status == Some(true) => "配对成功。",
        Action::AutoList => {
            devices = data.pairings.ok_or("无法读取待配对列表。")?;
            ""
        }
        Action::AutoPair(_) | Action::Cancel(_) if data.status == Some(true) => "",
        _ => return Err("操作未完成，请核对请求后重试。".into()),
    };
    Ok(Outcome { message, devices })
}

fn valid_device(device: &Device) -> bool {
    device.id.len() == 32
        && device.id.bytes().all(|b| b.is_ascii_hexdigit())
        && (1..=128).contains(&device.name.len())
        && !device.name.chars().any(char::is_control)
        && device.address.len() <= 128
        && !device.address.chars().any(char::is_control)
}

pub(super) fn safe_pairing_logs(directory: &Path) -> bool {
    let path = directory.join("config/sunshine.conf");
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    let mut config = String::new();
    if !matches!(
        file.take(262145).read_to_string(&mut config),
        Ok(0..=262144)
    ) {
        return false;
    }
    config.trim_start_matches('\u{feff}').lines().all(|line| {
        let line = line.split('#').next().unwrap_or_default().trim();
        let Some((key, value)) = line.split_once('=') else {
            return true;
        };
        !key.trim().eq_ignore_ascii_case("min_log_level")
            || matches!(
                value.trim(),
                "info" | "warning" | "error" | "fatal" | "none" | "2" | "3" | "4" | "5" | "6"
            )
    })
}

pub(super) struct PairingManager {
    cert: CertificateDer<'static>,
    port: u16,
    password: Zeroizing<String>,
}

impl PairingManager {
    pub(super) fn certificate_sha256(&self) -> [u8; 32] {
        Sha256::digest(&self.cert).into()
    }

    fn execute(
        &self,
        action: Action,
        pin: Zeroizing<String>,
        timeout: Duration,
    ) -> Result<Outcome, String> {
        execute_with_timeout(
            self.port,
            self.cert.clone(),
            action,
            Input {
                username: LOCAL_USER.into(),
                password: self.password.clone(),
                pin,
                ..Input::default()
            },
            timeout,
        )
    }

    pub(super) fn list(&self, timeout: Duration) -> Result<Vec<Device>, String> {
        self.execute(Action::AutoList, Zeroizing::default(), timeout)
            .map(|outcome| outcome.devices)
    }

    pub(super) fn pair(
        &self,
        device: Device,
        pin: Zeroizing<String>,
        timeout: Duration,
    ) -> Result<(), String> {
        self.execute(Action::AutoPair(device), pin, timeout)
            .map(|_| ())
    }

    pub(super) fn cancel(&self, device: Device, timeout: Duration) {
        let _ = self.execute(Action::Cancel(device), Zeroizing::default(), timeout);
    }
}

pub(super) struct Form {
    cert: CertificateDer<'static>,
    port: u16,
    input: Input,
    vault: Vault,
    setup: Option<super::Job<bool>>,
    managed: bool,
    manual: bool,
    job: Option<super::Job<Outcome>>,
    devices: Vec<Device>,
    selected: Option<usize>,
    message: String,
    last_visible: std::time::Instant,
}

fn field(ui: &mut Ui, label: &str, value: &mut String, secret: bool) {
    let mut output = egui::TextEdit::singleline(value)
        .password(secret)
        .hint_text(label)
        .char_limit(256)
        .show(ui);
    output.state.clear_undoer();
    output.state.store(ui.ctx(), output.response.id);
}

impl Form {
    pub(super) fn pairing_credentials(&self) -> (u16, CertificateDer<'static>, Vault) {
        (self.port, self.cert.clone(), self.vault.clone())
    }

    pub(super) fn new(directory: &Path, port: u16) -> Option<Self> {
        let cert = certificate(directory)?;
        let vault = Vault::new(directory, &cert);
        Some(Self {
            setup: Some(begin(port, cert.clone(), vault.clone())),
            vault,
            cert,
            port,
            input: Input::default(),
            managed: false,
            manual: false,
            job: None,
            devices: Vec::new(),
            selected: None,
            message: String::new(),
            last_visible: std::time::Instant::now(),
        })
    }

    pub(super) fn clear_if_hidden(&mut self) {
        if self.last_visible.elapsed() > Duration::from_secs(8) {
            self.input = Input::default();
            self.selected = None;
            self.devices.clear();
            self.job = None;
            self.message.clear();
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        self.clear_if_hidden();
        self.last_visible = std::time::Instant::now();
        if let Some(job) = &self.job {
            match job.get() {
                None => {
                    ui.spinner();
                    return;
                }
                Some(Err(error)) => self.message = error.clone(),
                Some(Ok(outcome)) => {
                    self.message = outcome.message.into();
                    self.devices = outcome.devices.clone();
                }
            }
            self.job = None;
        }
        if let Some(job) = &self.setup {
            match job.get() {
                None => {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                    return;
                }
                Some(Ok(managed)) => {
                    self.managed = *managed;
                    self.manual = !*managed;
                    self.message.clear();
                }
                Some(Err(error)) => {
                    self.message = error.clone();
                    self.manual = true;
                }
            }
            self.setup = None;
        }
        ui.small("仅连接本机。自动创建的管理密码由 Windows 保护，手动输入的密码和 PIN 不保存。");
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        if self.managed {
            if ui
                .checkbox(&mut self.manual, "改用已有管理员账号")
                .changed()
            {
                self.input = Input::default();
                self.devices.clear();
                self.selected = None;
                self.message.clear();
            }
        } else if ui.button("重新检查本机管理账号").clicked() {
            self.setup = Some(begin(self.port, self.cert.clone(), self.vault.clone()));
            self.input = Input::default();
            self.devices.clear();
            self.selected = None;
            return;
        }
        if self.manual {
            field(ui, "本机管理员账号", &mut self.input.username, false);
            field(ui, "本机管理员密码", &mut self.input.password, true);
        }
        let mut action = None;
        {
            if ui.button("查看待配对设备").clicked() {
                action = Some(Action::List);
            }
            for (index, device) in self.devices.iter().enumerate() {
                ui.radio_value(
                    &mut self.selected,
                    Some(index),
                    format!("{} · {}", device.name, device.address),
                );
            }
            if let Some(device) = self.selected.and_then(|index| self.devices.get(index)) {
                field(ui, "对方设备显示的 4 位 PIN", &mut self.input.pin, true);
                if ui.button("确认配对").clicked() {
                    action = Some(Action::Pair(device.clone()));
                }
            }
        }
        let Some(action) = action else { return };
        let username = self.input.username.trim();
        if self.manual
            && (username.is_empty() || username.contains(':') || self.input.password.is_empty())
        {
            self.message = "请输入有效的账号与密码，账号不能含冒号。".into();
            return;
        }
        if matches!(action, Action::Pair(_))
            && (self.input.pin.len() != 4 || !self.input.pin.bytes().all(|b| b.is_ascii_digit()))
        {
            self.message = "请输入 4 位数字 PIN。".into();
            return;
        }
        let mut input = std::mem::take(&mut self.input);
        self.input.username = input.username.clone();
        self.devices.clear();
        self.selected = None;
        let cert = self.cert.clone();
        let port = self.port;
        let saved = (!self.manual).then(|| self.vault.clone());
        self.job = Some(super::background(ui.ctx(), move || {
            if let Some(vault) = saved {
                input.username = LOCAL_USER.into();
                input.password = vault
                    .load()?
                    .ok_or("本机管理凭据不可用，请改用已有账号。")?;
            }
            execute(port, cert, action, input)
        }));
    }
}

pub(super) fn pairing_manager(
    (port, cert, vault): (u16, CertificateDer<'static>, Vault),
) -> Result<PairingManager, String> {
    let password = vault
        .load()?
        .ok_or("本机自动配对需要轻舟创建的管理凭据。")?;
    Ok(PairingManager {
        cert,
        port,
        password,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_welcome_can_initialize_an_account() {
        assert_eq!(fresh_account(200, None), Ok(true));
        assert_eq!(fresh_account(307, Some("/")), Ok(false));
        for status in [301, 302, 307, 401, 403, 500] {
            assert!(fresh_account(status, None).is_err());
        }
        assert!(fresh_account(200, Some("/")).is_err());
        assert!(fresh_account(307, Some("/other")).is_err());
    }
    #[test]
    fn requires_exact_certificate_and_loopback() {
        let cert = CertificateDer::from(vec![1, 2, 3]);
        let pin = Pin(cert.clone());
        let verify = |host: &'static str, leaf: &CertificateDer<'static>| {
            pin.verify_server_cert(
                leaf,
                &[],
                &ServerName::try_from(host).unwrap(),
                &[],
                UnixTime::now(),
            )
            .is_ok()
        };
        assert!(verify("127.0.0.1", &cert));
        assert!(!verify("127.0.0.2", &cert));
        assert!(!verify("127.0.0.1", &CertificateDer::from(vec![1, 2, 4])));
    }
    #[test]
    fn only_accepts_complete_pairing_requests() {
        let mut device = Device {
            id: "0".repeat(32),
            name: "Test".into(),
            address: "127.0.0.1".into(),
        };
        assert!(valid_device(&device));
        device.id.pop();
        assert!(!valid_device(&device));
    }

    #[test]
    fn verbose_sunshine_logging_disables_automatic_pairing() {
        let install = tempfile::tempdir().unwrap();
        let config = install.path().join("config");
        fs::create_dir(&config).unwrap();
        let file = config.join("sunshine.conf");
        assert!(safe_pairing_logs(install.path()));
        for level in ["debug", "verbose", "0", "1", "unknown"] {
            fs::write(&file, format!("min_log_level = {level}\n")).unwrap();
            assert!(!safe_pairing_logs(install.path()));
        }
        fs::write(&file, "min_log_level = info # local configuration\n").unwrap();
        assert!(safe_pairing_logs(install.path()));
    }
}
