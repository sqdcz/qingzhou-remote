# 端到端验证程序

验证 hbbs（信令）+ hbbr（中继）的最小可用链路，不依赖真实客户端 UI。

## 验证内容

1. 被控端经 UDP 完成 `RegisterPeer` + `RegisterPk`（后者才会在服务端内存建立在线槽位）
2. 被控端用自身 socket 发起 `PunchHoleRequest(force_relay)`，拿到中继地址
3. 两端以相同 UUID 向 hbbr 发 `RequestRelay`
4. 双向各传一次数据，验证中继真实配对并转发

## 构建与运行

```bash
cd remote-desktop/server
git submodule update --init --recursive
cargo build --release --bin hbbs --bin hbbr

# 用非回环地址启动（重要，见下方说明）
./target/release/hbbs -r 172.17.0.1:21117 &
./target/release/hbbr &

# 编译并运行验证
cd verify && cargo run --release
```

## 两个实现约束（已验证）

- **中继地址不能是 127.0.0.1。** hbbr 对回环地址的 TCP 连接会按"管理控制台指令"处理，
  直接关闭连接，不走配对逻辑。本机验证请使用网卡地址（如 docker0 的 172.17.0.1）。
- **注册与中继必须使用同一 UUID。** hbbs 会校验 `RegisterPk` 与后续请求的 UUID 一致性，
  不一致则丢弃并记 `uuid mismatch` 警告。

## 预期输出

```
[1] 被控端 UDP 注册 ID=888888888
[3] 被控端用自身 socket 发 PunchHoleRequest(force_relay)
    使用中继: 172.17.0.1:21117
[4] 两端向中继发 RequestRelay
[5] 被控端侧写入 20 字节（实际载荷 19 字节），观察主控端侧是否收到
    ✅ 主控端侧收到 19 字节: "hello-through-relay"
    ✅ 反向通道收到 21 字节: "reply-from-controller"
```
