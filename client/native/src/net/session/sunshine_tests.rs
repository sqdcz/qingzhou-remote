#[test]
fn sunshine_encrypted_session_gate_and_revocation() {
    use std::io::{Read, Write};
    use std::net::UdpSocket;
    let tcp = TcpListener::bind("127.0.0.1:48010").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let udp = UdpSocket::bind("127.0.0.1:48000").unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let packet = |op: u8, id: u32, port: u16, data: &[u8]| {
        let mut p = b"QZS1".to_vec();
        p.push(op);
        p.extend(id.to_be_bytes());
        p.extend(port.to_be_bytes());
        p.extend(data);
        p
    };
    for granted in [false, true] {
        let (viewer, host) = pair();
        let hello = packet(1, 17, 0, &[]);
        assert!(viewer.send_raw(Kind::SunshineStream, &hello).is_err());
        let key = crypto::random_secret();
        viewer.enable_e2ee(&key, true);
        host.enable_e2ee(&key, false);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            let (inputs, _) = mpsc::channel();
            let (others, _) = mpsc::channel();
            let geometry = Mutex::new(FrameGeometry {
                origin: (0, 0),
                source: (1, 1),
                encoded: (1, 1),
            });
            route_host_packets(
                host,
                HostPermissions {
                    files: true,
                    terminal: true,
                    sunshine_stream: granted,
                    ..Default::default()
                },
                &worker_stop,
                &geometry,
                |event| inputs.send(event).is_ok(),
                &others,
            );
        });
        viewer.send_raw(Kind::SunshineStream, &hello).unwrap();
        let ready = viewer.recv_timeout(Duration::from_millis(if granted { 2000 } else { 150 }));
        if !granted {
            assert!(ready.is_err());
            stop.store(true, Ordering::Release);
            worker.join().unwrap();
            continue;
        }
        assert_eq!(
            ready.unwrap(),
            (Kind::SunshineStream, packet(2, 17, 0, &[]))
        );
        viewer
            .send_raw(Kind::SunshineStream, &packet(3, 2, 48010, &[]))
            .unwrap();
        viewer
            .send_raw(Kind::SunshineStream, &packet(4, 2, 0, b"OPTIONS"))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut s = loop {
            match tcp.accept() {
                Ok((s, _)) => break s,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("{e}"),
            }
        };
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut data = [0; 7];
        s.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"OPTIONS");
        s.write_all(b"RTSP/1.0").unwrap();
        assert_eq!(
            viewer.recv_timeout(Duration::from_secs(2)).unwrap(),
            (Kind::SunshineStream, packet(4, 2, 0, b"RTSP/1.0"))
        );
        viewer
            .send_raw(Kind::SunshineStream, &packet(7, 0, 48000, b"PING"))
            .unwrap();
        let (n, peer) = udp.recv_from(&mut data).unwrap();
        assert_eq!(&data[..n], b"PING");
        udp.send_to(b"audio", peer).unwrap();
        assert_eq!(
            viewer.recv_timeout(Duration::from_secs(2)).unwrap(),
            (Kind::SunshineStream, packet(7, 0, 48000, b"audio"))
        );
        stop.store(true, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(s.read(&mut data).unwrap(), 0);
    }
}

#[test]
fn sunshine_only_handshake_and_tools_without_a_display() {
    const SID: SessionId = 308;
    let (mut client, mut server) = pair();
    let timeout = Duration::from_secs(3);
    let grants = HostPermissions {
        files: true,
        terminal: true,
        port_forward: true,
        sunshine_stream: true,
        ..Default::default()
    };
    let worker = thread::spawn(move || {
        let (codec, auth) = handshake_host_auth(
            &mut server,
            Some(SID),
            "stream",
            || panic!("screen queried"),
            timeout,
        )
        .unwrap();
        assert_eq!((auth.codecs, codec), (0x80, 0x80));
        Host::start(server, 1, codec, Arc::new(AtomicBool::new(false)), grants)
    });
    let (w, h, codec) =
        handshake_viewer(&mut client, SID, "stream", "test", 0x80, timeout).unwrap();
    assert_eq!((w, h, codec), (0, 0, 0x80));
    let host = worker.join().unwrap();
    assert_eq!(host.screen, (0, 0));
    // Exercise encrypted HELLO/READY without binding the desktop GameStream ports.
    let hello = b"QZS1\x01\0\0\0\x07\0\0";
    client.send_raw(Kind::SunshineStream, hello).unwrap();
    let (kind, bytes) = client.recv_timeout(timeout).unwrap();
    assert_eq!(kind, Kind::Control);
    assert!(matches!(decode::<Control>(&bytes), Ok(Control::HostPermissions(p)) if p == grants));
    #[cfg(windows)]
    {
        let (kind, bytes) = client.recv_timeout(timeout).unwrap();
        assert_eq!(kind, Kind::Control);
        assert!(matches!(decode::<Control>(&bytes), Ok(Control::StreamPairingAvailable)));
    }
    assert_eq!(
        client.recv_timeout(timeout).unwrap(),
        (Kind::SunshineStream, b"QZS1\x02\0\0\0\x07\0\0".to_vec())
    );
    #[cfg(windows)]
    {
        let request_message = |request| Msg::Control(Control::RequestStreamPairing { request, pin: 42 });
        let expect_failure = |request| {
            let (kind, bytes) = client.recv_timeout(timeout).unwrap();
            assert_eq!(kind, Kind::Control);
            assert!(matches!(decode::<Control>(&bytes), Ok(Control::StreamPairingFailed { request: received }) if received == request));
        };
        for request in [[7; 16], [8; 16], [9; 16]] {
            client.send(&request_message(request)).unwrap();
            assert!(matches!(client.recv_timeout(Duration::from_millis(150)), Err(mpsc::RecvTimeoutError::Timeout)));
            client.send(&Msg::Control(Control::CancelStreamPairing { request })).unwrap();
            expect_failure(request);
            client.send(&request_message(request)).unwrap();
            expect_failure(request);
        }
        client.send(&request_message([10; 16])).unwrap();
        expect_failure([10; 16]);
    }
    let viewer = Viewer::start(client, (w, h), codec, Arc::new(AtomicBool::new(false)));
    assert!(viewer.is_stream_only());
    assert!(viewer.inputs.is_none());
    assert!(viewer.with_canvas(|_| ()).is_none());
    assert!(viewer.snapshot().is_none());
    let until = Instant::now() + timeout;
    while viewer.rtt_ms().is_none() {
        assert!(Instant::now() < until, "no encrypted pong");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(viewer.stats().frames, 0);
    viewer.stop();
    host.shutdown();
}

#[cfg(windows)]
#[test]
fn windows_pairing_consumes_only_the_active_encrypted_reply() {
    let (client, host) = pair();
    let key = crypto::random_secret();
    client.enable_e2ee(&key, true);
    host.enable_e2ee(&key, false);
    let viewer = Viewer::start(client, (0, 0), CODEC_SUNSHINE, Arc::new(AtomicBool::new(false)));
    let send = |control| host.send(&Msg::Control(control)).unwrap();
    assert!(!viewer.supports_app_pairing());
    send(Control::StreamPairingAvailable);
    send(Control::HostPermissions(HostPermissions { sunshine_stream: true, ..Default::default() }));
    let deadline = Instant::now() + Duration::from_secs(2);
    while viewer.host_permissions().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!viewer.supports_app_pairing());
    send(Control::StreamPairingAvailable);
    while !viewer.supports_app_pairing() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let start = viewer.pairing_starter();
    let (done, result) = mpsc::channel();
    let handle = thread::spawn(move || done.send(start()).ok());
    let (request, pin) = loop {
        let (_, body) = host.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
        if let Ok(Control::RequestStreamPairing { request, pin }) = decode(&body) {
            break (request, pin);
        }
    };
    let mut other = request;
    other[0] ^= 1;
    send(Control::StreamPairingReady { request: other, certificate_sha256: [2; 32] });
    assert!(matches!(result.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout)));
    send(Control::StreamPairingReady { request, certificate_sha256: [3; 32] });
    let ticket = result.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    assert_eq!((ticket.request, ticket.pin, ticket.certificate), (request, pin, [3; 32]));
    drop(ticket);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (_, body) = host.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
        if matches!(decode::<Control>(&body), Ok(Control::CancelStreamPairing { request: id }) if id == request) {
            break;
        }
    }
    handle.join().unwrap();
    viewer.stop();
}


#[test]
fn sunshine_only_rejects_legacy_or_nonzero_screen_ack() {
    const SID: SessionId = 309;
    for (codec, screen) in [
        (CODEC_JPEG, (0, 0)),
        (CODEC_H264, (1280, 720)),
        (0x80, (1, 0)),
    ] {
        let (mut client, mut server) = pair();
        let timeout = Duration::from_secs(3);
        let worker = thread::spawn(move || {
            assert_eq!(server.recv_timeout(timeout).unwrap().0, Kind::Auth);
            server
                .send(&Msg::AuthAck(AuthAck {
                    ok: true,
                    reason: String::new(),
                    screen,
                    codec,
                }))
                .unwrap();
            server
        });
        let err = handshake_viewer(&mut client, SID, "stream", "test", 0x80, timeout).unwrap_err();
        assert!(err.contains("Sunshine"));
        worker.join().unwrap().close();
    }
}
