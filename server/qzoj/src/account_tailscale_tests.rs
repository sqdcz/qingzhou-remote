use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use ureq::rustls::{
    self,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};

#[test]
fn unassigned_sources_never_fetch() {
    let config = br#"{"alice":{"client_id":"id","client_secret":"secret","node_ids":[]}}"#;
    for (account, configured) in [("Alice", false), ("alice", true)] {
        assert_eq!(
            directory(Some(&config[..]), account, |_| panic!(
                "unexpected network access"
            )),
            (200, json!({"configured":configured,"devices":[]}))
        );
    }
    assert_eq!(directory(Some(&b"{}!"[..]), "alice", |_| panic!()).0, 503);
}

#[test]
fn scoped_token_and_filtered_devices_over_https() {
    let ca = include_bytes!("../tests/fixtures/tailscale-loopback/ca.der");
    let cert = include_bytes!("../tests/fixtures/tailscale-loopback/localhost.der");
    let key = include_bytes!("../tests/fixtures/tailscale-loopback/localhost-test-key.der");
    let server = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert.to_vec())],
                PrivatePkcs8KeyDer::from(key.to_vec()).into(),
            )
            .unwrap(),
    );
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(ca.to_vec())).unwrap();
    let tls = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let agent = ureq::AgentBuilder::new()
        .tls_config(Arc::new(tls))
        .redirects(0)
        .timeout(Duration::from_secs(5))
        .build();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("https://{}", listener.local_addr().unwrap());
    let peer = std::thread::spawn(move || {
        for step in 0..2 {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let stream = rustls::StreamOwned::new(
                rustls::ServerConnection::new(server.clone()).unwrap(),
                socket,
            );
            let mut reader = BufReader::new(stream);
            let mut request = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            let response = if step == 0 {
                assert!(request.starts_with("POST /api/v2/oauth/token HTTP/1.1"));
                let headers = request.to_ascii_lowercase();
                let length: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                let mut data = vec![0; length];
                reader.read_exact(&mut data).unwrap();
                let form = String::from_utf8(data).unwrap();
                for field in [
                    "client_id=test",
                    "client_secret=secret",
                    "scope=devices%3Acore%3Aread",
                    "grant_type=client_credentials",
                ] {
                    assert!(form.split('&').any(|f| f == field));
                }
                json!({"access_token":"test-bearer","token_type":"Bearer"})
            } else {
                assert!(
                    request.starts_with("GET /api/v2/tailnet/-/devices?fields=default HTTP/1.1")
                );
                assert!(request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer test-bearer"));
                json!({"devices": [
                    {"nodeId":"n1","name":"mine","os":"linux","addresses":["100.64.1.1"],"user":"private"},
                    {"nodeId":"n2","name":"hidden"}
                ]})
            };
            let payload = response.to_string();
            write!(reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                payload.len(), payload).unwrap();
            reader.get_mut().flush().unwrap();
        }
    });
    let source = Source {
        client_id: "test".into(),
        client_secret: "secret".into(),
        node_ids: HashSet::from(["n1".into()]),
    };
    let output = fetch(
        &source,
        &agent,
        &format!("{base}/api/v2/oauth/token"),
        &format!("{base}/api/v2/tailnet/-/devices?fields=default"),
    )
    .unwrap();
    peer.join().unwrap();
    assert_eq!(
        output,
        json!([{"id":"n1","name":"mine","addresses":["100.64.1.1"],"os":"linux"}])
    );
}
