use qzoj_proto::{
    nodes::NodeConfig,
    profile::{NodeProfile, SelectionPolicy, MAX_JSON_BYTES},
    *,
};
use serde_json::{json, Value};

fn example() -> Value {
    json!({"version":1,"name":"家庭","signals":["node.example:21116"],"relays":["relay.example:21117"],"policy":{"mode":"forced_relay","address":"relay.example:21117"}})
}

#[test]
fn documentation_is_a_cross_platform_wire_vector() {
    let spec = include_str!("../../docs/节点配置格式.md");
    let sample = |marker| {
        spec.lines()
            .skip_while(|line| *line != marker)
            .nth(1)
            .unwrap()
    };
    let json = sample("```json");
    let link = sample("```text");
    let profile = NodeProfile::import(json).unwrap();
    assert_eq!(profile, NodeProfile::import(link).unwrap());
    assert_eq!(profile.export_json().unwrap(), json);
    assert_eq!(profile.invite_link().unwrap(), link);
    assert_eq!(profile.qr_payload().unwrap(), link);
    assert_eq!(profile.forced_relay(), Some("relay.example:21117"));
}

#[test]
fn rejects_secret_fields_and_malformed_inputs() {
    let mut bad = Vec::new();
    for field in ["password", "token", "device_id", "private_key"] {
        let mut config = example();
        config[field] = json!("sensitive");
        bad.push(config);
    }
    for mode in ["automatic", "ordered", "forced_relay", "locked_signal"] {
        let mut config = example();
        config["policy"] = if mode == "automatic" || mode == "ordered" {
            json!({"mode":mode})
        } else {
            config["policy"].clone()
        };
        config["policy"]["mode"] = json!(mode);
        config["policy"]["token"] = json!("sensitive");
        bad.push(config);
    }
    for (field, value) in [
        ("version", json!(2)),
        ("signals", json!([])),
        ("name", json!("\n")),
        ("signals", json!(["user:secret@node.example:50"])),
        ("signals", json!(["node:1", "NODE.:1"])),
        ("policy", json!({"mode":"automatic","address":"node:1"})),
        (
            "policy",
            json!({"mode":"forced_relay","address":"missing:1"}),
        ),
        (
            "policy",
            json!({"mode":"locked_signal","address":"relay.example:21117"}),
        ),
        ("signals", json!(["host:0"])),
    ] {
        let mut config = example();
        config[field] = value;
        bad.push(config);
    }
    for value in bad {
        assert!(NodeProfile::import(&value.to_string()).is_err(), "{value}");
    }
    for link in [
        "qingzhou://profile/v1/%%%",
        "qingzhou://profile/v1/QQ==",
        "qingzhou://profile/v2/e30",
        "qingzhou://profile/v1/_w",
        "{}",
    ] {
        assert!(NodeProfile::import(link).is_err());
    }
    assert!(NodeProfile::import(&"x".repeat(2 * MAX_JSON_BYTES)).is_err());
}

#[test]
fn migration_and_signal_selection_preserve_order_and_pins() {
    let mut legacy = NodeConfig {
        nodes: vec![" NODE.:2016 ".into(), "[::1]:9".into(), "node:2016".into()],
        parallel: false,
    };
    for parallel in [false, true] {
        legacy.parallel = parallel;
        let mut profile = NodeProfile::from_legacy("迁移", &legacy).unwrap();
        assert_eq!(profile.signals, ["node:2016", "[::1]:9"]);
        assert!(profile.relays.is_empty());
        assert_eq!(
            profile.signal_config().unwrap(),
            NodeConfig {
                nodes: profile.signals.clone(),
                parallel
            }
        );
        profile.policy = SelectionPolicy::LockedSignal {
            address: "[0:0::1]:9".into(),
        };
        assert_eq!(
            profile.signal_config().unwrap(),
            NodeConfig::single("[::1]:9".into())
        );
        assert_eq!(profile.forced_relay(), None);
    }
}

#[test]
fn sunshine_routes_are_optional_and_distinct_from_signaling() {
    let mut profile = NodeProfile::import(&example().to_string()).unwrap();
    assert!(profile.sunshine_hosts.is_empty());
    profile.sunshine_hosts = vec!["192.168.1.8:47989".into(), "GAME.EXAMPLE.:47989".into()];
    let imported = NodeProfile::import(&profile.invite_link().unwrap()).unwrap();
    assert_eq!(
        imported.sunshine_hosts,
        ["192.168.1.8:47989", "game.example:47989"]
    );
    assert_eq!(
        imported.signal_config().unwrap().nodes,
        ["node.example:21116"]
    );
    profile
        .sunshine_hosts
        .push("user:password@game.example:47989".into());
    assert!(profile.export_json().is_err());
}

#[test]
fn large_profiles_can_still_be_shared_as_files_or_links() {
    let mut profile = NodeProfile::import(&example().to_string()).unwrap();
    profile
        .relays
        .extend((0..31).map(|i| format!("{}.r{i}.example:12345", "a".repeat(63))));
    assert!(profile.qr_payload().is_err());
    assert_eq!(
        NodeProfile::import(&profile.invite_link().unwrap()).unwrap(),
        profile
    );
    profile.relays.push("overflow.example:42".into());
    assert!(profile.export_json().is_err());
}

#[test]
fn preferred_relay_keeps_legacy_request_prefix() {
    let request = PinnedRelayRequest {
        session: 7,
        target: "123456789".into(),
        relay: "relay.example:21117".into(),
    };
    let bytes = Msg::PreferredRelayRequest(request.clone())
        .encode()
        .unwrap();
    let (kind, payload, _) = take_frame(&bytes).unwrap().unwrap();
    assert_eq!(kind, Kind::RelayRequest);
    let legacy: RelayRequest = decode(payload).unwrap();
    assert_eq!(
        (legacy.session, legacy.target.as_str()),
        (request.session, request.target.as_str())
    );
    assert_eq!(
        decode::<PinnedRelayRequest>(payload).unwrap().relay,
        request.relay
    );
    assert!(matches!(
        Msg::decode(kind, payload).unwrap(),
        Msg::RelayRequest(_)
    ));
}

#[test]
fn relay_requests_dispatch_as_distinct_wire_kinds() {
    for (kind, id) in [
        (Kind::PinnedRelayRequest, 32),
        (Kind::ResumeRelayRequest, 34),
    ] {
        let req = PinnedRelayRequest {
            session: 42,
            target: "123456789".into(),
            relay: "relay.example:21117".into(),
        };
        let msg = if id == 32 {
            Msg::PinnedRelayRequest(req)
        } else {
            Msg::ResumeRelayRequest(req)
        };
        let bytes = msg.encode().unwrap();
        assert_eq!(bytes[4], id);
        let (decoded, payload, len) = take_frame(&bytes).unwrap().unwrap();
        assert_eq!((decoded, len), (kind, bytes.len()));
        assert_eq!(
            Msg::decode(decoded, payload).unwrap().encode().unwrap(),
            bytes
        );
        register_all();
        assert!(ops_of(id.into()).is_some());
    }
}
