use qzoj_proto::*;

fn main() {
    let inc = Incoming {
        session: 123456789,
        from: "362851261".into(),
        from_name: "cubebox".into(),
        from_platform: Platform::Linux,
        ask_confirm: true,
        peer_public: Some("1.2.3.4".into()),
        pwd: "94nzg7".into(),
    };
    let framed = encode_msg(Kind::Incoming, &inc);
    println!("encode_msg 总长 {}", framed.len());
    // 模拟 Conn 读线程：先剥帧头
    let mut buf = framed.clone();
    match take_frame(&buf) {
        Ok(Some((kind, payload, used))) => {
            println!("剥出 kind={kind:?} payload={} 字节 used={used}", payload.len());
            match decode::<Incoming>(payload) {
                Ok(v) => println!("解码成功 {v:?}"),
                Err(e) => println!("解码失败 {e}"),
            }
        }
        Ok(None) => println!("帧不完整"),
        Err(e) => println!("剥帧失败 {e}"),
    }
    buf.clear();
}
