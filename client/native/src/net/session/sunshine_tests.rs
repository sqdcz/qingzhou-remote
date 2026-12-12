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
