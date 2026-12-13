//! Native management for our own portable host. No URLs, proxy settings or
//! trust anchors come from the remote peer. Never display or log raw responses.
use base64::{engine::general_purpose::STANDARD, Engine};
use egui::Ui;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{pem::PemObject, CertificateDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path, sync::Arc, time::Duration};
use zeroize::Zeroizing;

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
struct Device {
    id: String,
    name: String,
    address: String,
}

enum Action {
    Create,
    List,
    Pair(Device),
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

fn execute(
    port: u16,
    cert: CertificateDer<'static>,
    action: Action,
    input: Input,
) -> Result<Outcome, String> {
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
        if let Action::Pair(device) = &action {
            let body = payload(
                serde_json::to_vec(&Approval {
                    pairing_id: &device.id,
                    name: &device.name,
                    pin: &input.pin,
                })
                .map_err(|_| "请求格式错误")?,
            );
            agent
                .post(&target)
                .set("Authorization", &auth)
                .set("Content-Type", "application/json")
                .send_bytes(&body)
        } else {
            agent.get(&target).set("Authorization", &auth).call()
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
            devices.retain(valid_device);
            if devices.is_empty() {
                "暂无待配对设备。"
            } else {
                "请核对设备，重新输入管理员密码和对方显示的 PIN 后确认。"
            }
        }
        Action::Create if data.status == Some(true) => {
            "管理员创建成功，请使用新账号查看待配对设备。"
        }
        Action::Pair(_) if data.status == Some(true) => "配对成功。",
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

pub(super) struct Form {
    cert: CertificateDer<'static>,
    port: u16,
    input: Input,
    create: bool,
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
    pub(super) fn new(directory: &Path, port: u16) -> Option<Self> {
        Some(Self {
            cert: certificate(directory)?,
            port,
            input: Input::default(),
            create: false,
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
                    self.create = false;
                }
            }
            self.job = None;
        }
        ui.small("仅连接本机共享服务，轻舟不保存管理员密码或 PIN。");
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        if ui.checkbox(&mut self.create, "首次创建管理员").changed() {
            self.input = Input::default();
            self.devices.clear();
            self.selected = None;
            self.message.clear();
        }
        field(ui, "本机管理员账号", &mut self.input.username, false);
        field(ui, "本机管理员密码", &mut self.input.password, true);
        let mut action = None;
        if self.create {
            field(ui, "再次输入密码", &mut self.input.confirm, true);
            if ui.button("创建本机管理员").clicked() {
                action = Some(Action::Create);
            }
        } else {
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
        if username.is_empty() || username.contains(':') || self.input.password.is_empty() {
            self.message = "请输入有效的账号与密码，账号不能含冒号。".into();
            return;
        }
        if self.create && self.input.password != self.input.confirm {
            self.message = "两次密码输入不一致。".into();
            return;
        }
        if matches!(action, Action::Pair(_))
            && (self.input.pin.len() != 4 || !self.input.pin.bytes().all(|b| b.is_ascii_digit()))
        {
            self.message = "请输入 4 位数字 PIN。".into();
            return;
        }
        let input = std::mem::take(&mut self.input);
        self.input.username = input.username.clone();
        self.devices.clear();
        self.selected = None;
        let cert = self.cert.clone();
        let port = self.port;
        self.job = Some(super::background(ui.ctx(), move || {
            execute(port, cert, action, input)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_exact_certificate_and_loopback() {
        let cert = CertificateDer::from(vec![1, 2, 3]);
        let pin = Pin(cert.clone());
        let verify = |host: &'static str, leaf: &CertificateDer<'static>| {
            pin.verify_server_cert(
                leaf,
                &ServerName::try_from(host).unwrap(),
                &[],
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
}
