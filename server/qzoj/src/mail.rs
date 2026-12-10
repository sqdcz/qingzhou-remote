//! Shared SMTP transport. Callers authorize the recipient before constructing a message.

use serde::Serialize;
use std::fmt;
use std::io::Write;
use std::net::IpAddr;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

pub(crate) const MAX_SUBJECT_BYTES: usize = 160;
pub(crate) const MAX_BODY_BYTES: usize = 4000;
const HELPER: &str = include_str!("smtp_helper.py");
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(15);
static DELIVERY_SLOTS: Semaphore = Semaphore::const_new(4);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MailError {
    Unconfigured,
    InvalidConfiguration,
    InvalidRecipient,
    InvalidSubject,
    InvalidBody,
    Busy,
    HelperUnavailable,
    HelperFailed,
    ConnectFailed,
    TlsFailed,
    AuthFailed,
    SenderRejected,
    RecipientRejected,
    MessageRejected,
    Timeout,
    DeliveryUnknown,
}

impl MailError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Unconfigured => "smtp_unconfigured",
            Self::InvalidConfiguration => "smtp_invalid_configuration",
            Self::InvalidRecipient => "mail_invalid_recipient",
            Self::InvalidSubject => "mail_invalid_subject",
            Self::InvalidBody => "mail_invalid_body",
            Self::Busy => "smtp_busy",
            Self::HelperUnavailable => "smtp_helper_unavailable",
            Self::HelperFailed => "smtp_helper_failed",
            Self::ConnectFailed => "smtp_connect_failed",
            Self::TlsFailed => "smtp_tls_failed",
            Self::AuthFailed => "smtp_auth_failed",
            Self::SenderRejected => "smtp_sender_rejected",
            Self::RecipientRejected => "smtp_recipient_rejected",
            Self::MessageRejected => "smtp_message_rejected",
            Self::Timeout => "smtp_timeout",
            Self::DeliveryUnknown => "smtp_delivery_unknown",
        }
    }
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Security {
    Ssl,
    Starttls,
    Plain,
}

#[derive(Serialize)]
pub(crate) struct MailConfig {
    host: String,
    port: u16,
    security: Security,
    username: Option<String>,
    password: Option<String>,
    from: String,
    from_name: String,
    #[serde(skip)]
    python: String,
}

impl MailConfig {
    pub(crate) fn from_env() -> Result<Option<Self>, MailError> {
        Self::from_lookup(|name| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(std::env::VarError::NotUnicode(_)) => Err(MailError::InvalidConfiguration),
        })
    }

    fn from_lookup(
        get: impl Fn(&str) -> Result<Option<String>, MailError>,
    ) -> Result<Option<Self>, MailError> {
        let Some(host) = get("QZOJ_SMTP_HOST")?.filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let ip = host.parse::<IpAddr>().ok();
        if ip.is_none() && !valid_domain(&host) {
            return Err(MailError::InvalidConfiguration);
        }
        let security = match get("QZOJ_SMTP_SECURITY")?.as_deref().unwrap_or("ssl") {
            "ssl" => Security::Ssl,
            "starttls" => Security::Starttls,
            "plain" if ip.is_some_and(|ip| ip.is_loopback()) => Security::Plain,
            _ => return Err(MailError::InvalidConfiguration),
        };
        let port = match get("QZOJ_SMTP_PORT")? {
            Some(raw) => raw.parse::<u16>().ok().filter(|port| *port != 0),
            None => match security {
                Security::Ssl => Some(465),
                Security::Starttls => Some(587),
                Security::Plain => None,
            },
        }
        .ok_or(MailError::InvalidConfiguration)?;
        let username = get("QZOJ_SMTP_USERNAME")?.filter(|value| !value.is_empty());
        let password = get("QZOJ_SMTP_PASSWORD")?.filter(|value| !value.is_empty());
        match (&username, &password) {
            (None, None) => {}
            (Some(user), Some(password))
                if !matches!(security, Security::Plain)
                    && valid_auth_field(user)
                    && valid_auth_field(password) => {}
            _ => return Err(MailError::InvalidConfiguration),
        }
        let from = get("QZOJ_SMTP_FROM")?
            .filter(|address| valid_address(address))
            .ok_or(MailError::InvalidConfiguration)?;
        let from_name = get("QZOJ_SMTP_FROM_NAME")?.unwrap_or_else(|| "轻舟远程".into());
        if from_name.len() > MAX_SUBJECT_BYTES || from_name.chars().any(is_header_control) {
            return Err(MailError::InvalidConfiguration);
        }
        let python = get("QZOJ_SMTP_PYTHON")?.unwrap_or_else(|| {
            if cfg!(windows) {
                "python".into()
            } else {
                "python3".into()
            }
        });
        if python.trim().is_empty() || python.chars().any(char::is_control) {
            return Err(MailError::InvalidConfiguration);
        }
        Ok(Some(Self {
            host,
            port,
            security,
            username,
            password,
            from,
            from_name,
            python,
        }))
    }

    /// Submit a single message and wait for the SMTP server to acknowledge it.
    pub(crate) async fn send(&self, to: &str, subject: &str, text: &str) -> Result<(), MailError> {
        validate_message(to, subject, text)?;
        let permit = DELIVERY_SLOTS.try_acquire().map_err(|_| MailError::Busy)?;
        let payload = serde_json::to_vec(&Delivery {
            config: self,
            to,
            subject,
            text,
        })
        .map_err(|_| MailError::HelperFailed)?;
        let python = self.python.clone();
        let deadline = Instant::now() + DELIVERY_TIMEOUT;
        let mut delivery = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            run_helper(&python, payload, deadline)
        });
        match tokio::time::timeout_at(deadline.into(), &mut delivery).await {
            Ok(result) => result.map_err(|_| MailError::HelperFailed)?,
            Err(_) => {
                delivery.abort(); // Cancels queued work. Running helpers enforce the same deadline.
                Err(MailError::DeliveryUnknown)
            }
        }
    }
}

#[derive(Serialize)]
struct Delivery<'a> {
    config: &'a MailConfig,
    to: &'a str,
    subject: &'a str,
    text: &'a str,
}

/// Reports whether the operator has supplied valid SMTP settings.
pub(crate) fn configured() -> bool {
    matches!(MailConfig::from_env(), Ok(Some(_)))
}

pub(crate) async fn send(to: &str, subject: &str, text: &str) -> Result<(), MailError> {
    MailConfig::from_env()?
        .ok_or(MailError::Unconfigured)?
        .send(to, subject, text)
        .await
}

pub(crate) fn validate_message(to: &str, subject: &str, text: &str) -> Result<(), MailError> {
    if !valid_address(to) {
        return Err(MailError::InvalidRecipient);
    }
    if subject.len() > MAX_SUBJECT_BYTES
        || subject.trim().is_empty()
        || subject.chars().any(is_header_control)
    {
        return Err(MailError::InvalidSubject);
    }
    if text.len() > MAX_BODY_BYTES
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(MailError::InvalidBody);
    }
    Ok(())
}

fn is_header_control(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn valid_auth_field(value: &str) -> bool {
    value.len() <= 1024
        && value
            .bytes()
            .all(|byte| byte.is_ascii() && !byte.is_ascii_control())
}

pub(crate) fn valid_address(address: &str) -> bool {
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    address.len() <= 254
        && local.len() <= 64
        && local.split('.').all(|atom| {
            !atom.is_empty()
                && atom.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&byte)
                })
        })
        && valid_domain(domain)
}

fn valid_domain(domain: &str) -> bool {
    domain.len() <= 253
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn run_helper(python: &str, payload: Vec<u8>, deadline: Instant) -> Result<(), MailError> {
    if Instant::now() >= deadline {
        return Err(MailError::Timeout);
    }
    let mut command = Command::new(python);
    command
        .args(["-I", "-c", HELPER])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "PATH",
        "SystemRoot",
        "WINDIR",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|_| MailError::HelperUnavailable)?;
    if Instant::now() >= deadline {
        let _ = child.kill();
        let _ = child.wait();
        return Err(MailError::Timeout);
    }
    let mut stdin = child.stdin.take().expect("SMTP helper stdin is piped");
    // A stalled helper can fill the pipe. Keep the deadline on the supervisor thread.
    let writer = std::thread::Builder::new().spawn(move || stdin.write_all(&payload));
    let status = if writer.is_ok() {
        loop {
            match child.try_wait() {
                Ok(Some(status)) => break map_exit(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => break Err(MailError::DeliveryUnknown),
                Err(_) => break Err(MailError::HelperFailed),
            }
        }
    } else {
        Err(MailError::HelperFailed)
    };
    // Kill on deadline or supervisor failure, which also closes the reader before joining.
    let _ = child.kill();
    let _ = child.wait();
    if let Ok(writer) = writer {
        if !matches!(writer.join(), Ok(Ok(()))) && status.is_ok() {
            return Err(MailError::HelperFailed);
        }
    }
    status
}

fn map_exit(status: ExitStatus) -> Result<(), MailError> {
    Err(match status.code() {
        Some(0) => return Ok(()),
        Some(10) => MailError::InvalidConfiguration,
        Some(11) => MailError::ConnectFailed,
        Some(12) => MailError::TlsFailed,
        Some(13) => MailError::AuthFailed,
        Some(14) => MailError::SenderRejected,
        Some(15) => MailError::RecipientRejected,
        Some(16) => MailError::MessageRejected,
        Some(17) => MailError::Timeout,
        Some(18) => MailError::DeliveryUnknown,
        _ => MailError::HelperFailed,
    })
}
