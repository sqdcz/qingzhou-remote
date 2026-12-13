//! Read-only inspection of an existing Sunshine installation.
use std::{
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

const DEFAULT_PORT: u16 = 47989;

pub(crate) struct Report {
    pub(crate) installed: bool,
    pub(crate) config: String,
    pub(crate) port: Option<u16>,
    pub(crate) responding: bool,
    pub(crate) management_listening: bool,
}

fn config_port(path: &Path) -> (String, Option<u16>) {
    let mut data = String::new();
    let result = fs::File::open(path).and_then(|file| file.take(262145).read_to_string(&mut data));
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ("未找到配置文件，检查默认端口".into(), Some(DEFAULT_PORT))
        }
        Err(e) => (format!("读取配置失败：{e}"), None),
        Ok(len) if len > 262144 => ("配置文件过大，未读取".into(), None),
        Ok(_) => {
            let value = data
                .trim_start_matches('\u{feff}')
                .lines()
                .filter_map(|line| {
                    let (key, value) = line.split('#').next()?.split_once('=')?;
                    (key.trim() == "port").then(|| value.trim())
                })
                .next();
            let port = value
                .unwrap_or("47989")
                .parse::<u16>()
                .ok()
                .filter(|p| (1..65535).contains(p));
            let status = if port.is_some() {
                "已读取配置文件"
            } else {
                "配置中的 port 无效"
            };
            (status.into(), port)
        }
    }
}

// Sunshine's public GameStream status endpoint is read-only and needs no pairing credentials.
fn server_info(port: u16) -> io::Result<bool> {
    let timeout = Duration::from_millis(900);
    let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout)?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "GET /serverinfo HTTP/1.0\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n"
    )?;
    let deadline = Instant::now() + timeout;
    let mut data = Vec::new();
    let mut chunk = [0; 2048];
    while data.len() < 32768 && Instant::now() < deadline {
        stream.set_read_timeout(Some(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        ))?;
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
        if data.windows(7).any(|w| w == b"</root>") {
            break;
        }
    }
    let response = String::from_utf8_lossy(&data);
    Ok(response
        .split_once("\r\n\r\n")
        .is_some_and(|(headers, body)| {
            headers
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                == Some("200")
                && ["<root ", "<appversion>", "<PairStatus>", "</root>"]
                    .iter()
                    .all(|tag| body.contains(tag))
        }))
}

// Check the local status and management ports without sending an HTTP
// request to a potentially unrelated process before launch.
pub(super) fn preflight(directory: &Path) -> Result<(), String> {
    let (message, port) = config_port(&directory.join("config/sunshine.conf"));
    let port = port.ok_or(message)?;
    for candidate in [port, port + 1] {
        if TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, candidate).into(),
            Duration::from_millis(300),
        )
        .is_ok()
        {
            return Err(format!(
                "本机端口 {candidate} 已被占用，轻舟不会接管已有服务。请检测已有安装。"
            ));
        }
    }
    Ok(())
}

pub(crate) fn inspect(directory: &Path) -> Report {
    let installed = directory.join("sunshine.exe").is_file();
    let (config, port) = config_port(&directory.join("config/sunshine.conf"));
    let responding = port.is_some_and(|port| server_info(port).unwrap_or(false));
    // The Web UI can remain available while the capture/streaming endpoint is offline.
    let management_listening = installed
        && !responding
        && port.is_some_and(|p| {
            TcpStream::connect_timeout(
                &(Ipv4Addr::LOCALHOST, p + 1).into(),
                Duration::from_millis(300),
            )
            .is_ok()
        });
    Report {
        management_listening,
        installed,
        config,
        port,
        responding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn detects_existing_install_and_custom_port_without_modifying_configuration() {
        let (listener, management) = loop {
            let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = tcp.local_addr().unwrap().port();
            if let Some(web_port) = port.checked_add(1) {
                if let Ok(web) = TcpListener::bind((Ipv4Addr::LOCALHOST, web_port)) {
                    break (tcp, web);
                }
            }
        };
        let port = listener.local_addr().unwrap().port();
        let directory =
            std::env::temp_dir().join(format!("qingzhou-sunshine-{}-{port}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        fs::create_dir(directory.join("config")).unwrap();
        let config = directory.join("config/sunshine.conf");
        let contents = format!("# port = 1\nport = {port} # custom\n");
        fs::write(&config, &contents).unwrap();
        fs::write(directory.join("sunshine.exe"), b"fixture only").unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            std::io::BufRead::read_line(&mut io::BufReader::new(&stream), &mut request).unwrap();
            assert_eq!(request, "GET /serverinfo HTTP/1.0\r\n");
            stream.write_all(b"HTTP/1.0 200 OK\r\n\r\n<root status_code=\"200\"><appversion>7</appversion><PairStatus>0</PairStatus></root>").unwrap();
        });
        let result = inspect(&directory);
        server.join().unwrap();
        assert!(result.installed && result.responding);
        assert_eq!(result.port, Some(port));
        assert!(preflight(&directory).is_err());
        let management_only = inspect(&directory);
        assert!(!management_only.responding && management_only.management_listening);
        drop(management);
        assert!(preflight(&directory).is_ok());
        assert_eq!(fs::read_to_string(&config).unwrap(), contents);
        fs::write(&config, "port = 65535").unwrap();
        assert_eq!(config_port(&config).1, None);
        fs::remove_file(&config).unwrap();
        assert_eq!(config_port(&config).1, Some(DEFAULT_PORT));
        fs::remove_dir_all(directory).unwrap();
    }
}
