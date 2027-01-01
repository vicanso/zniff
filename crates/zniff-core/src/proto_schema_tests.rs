use super::*;

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn encode_ld(field: u32, payload: &[u8], out: &mut Vec<u8>) {
    encode_varint(((field as u64) << 3) | 2, out);
    encode_varint(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

fn grpc_frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(0);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn decodes_grpc_service_rpc_nested_enum_packed_and_map() {
    let proto = r#"
        syntax = "proto3";
        package vicanso.user.v1;

        enum Status {
            STATUS_UNSPECIFIED = 0;
            STATUS_ACTIVE = 1;
        }

        message Address {
            string city = 1;
        }

        message GetUserReply {
            sint32 delta = 1;
            string name = 2;
            Status status = 3;
            Address address = 4;
            repeated int32 scores = 5 [packed = true];
            map<string, string> tags = 6;
        }

        service UserService {
            rpc GetUser (Address) returns (GetUserReply);
        }
    "#;

    let reg = ProtoRegistry::from_proto_sources([proto]);

    let mut addr = Vec::new();
    encode_ld(1, b"Shenzhen", &mut addr);

    let mut packed = Vec::new();
    encode_varint(10, &mut packed);
    encode_varint(20, &mut packed);

    let mut map_entry = Vec::new();
    encode_ld(1, b"env", &mut map_entry);
    encode_ld(2, b"prod", &mut map_entry);

    let mut reply = Vec::new();
    // field 1: sint32 -5 => zigzag = 9
    encode_varint(1 << 3, &mut reply);
    encode_varint(9, &mut reply);
    // field 2: string "Alice"
    encode_ld(2, b"Alice", &mut reply);
    // field 3: enum STATUS_ACTIVE (1)
    encode_varint(3 << 3, &mut reply);
    encode_varint(1, &mut reply);
    // field 4: nested Address
    encode_ld(4, &addr, &mut reply);
    // field 5: packed repeated int32 [10, 20]
    encode_ld(5, &packed, &mut reply);
    // field 6: map<string, string> {"env": "prod"}
    encode_ld(6, &map_entry, &mut reply);

    let framed = grpc_frame(&reply);
    let decoded = reg
        .decode_body("/vicanso.user.v1.UserService/GetUser", &framed, None, true)
        .expect("should resolve gRPC RPC reply and decode");

    assert_eq!(decoded.message_name, "vicanso.user.v1.GetUserReply");
    let val: Value = serde_json::from_slice(&decoded.json_bytes).unwrap();
    assert_eq!(val["delta"], -5);
    assert_eq!(val["name"], "Alice");
    assert_eq!(val["status"], "STATUS_ACTIVE");
    assert_eq!(val["address"]["city"], "Shenzhen");
    assert_eq!(val["scores"], json!([10, 20]));
    assert_eq!(val["tags"]["env"], "prod");
}

#[test]
fn registry_cache_respects_ttl_when_enabled_and_reloads_when_zero() {
    let dir = std::env::temp_dir().join(format!(
        "zniff-proto-ttl-{}",
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let proto = dir.join("sample.proto");
    fs::write(
        &proto,
        "syntax = \"proto3\"; message Ping { string msg = 1; }",
    )
    .unwrap();

    let first = load_registry_cached_with_ttl(&dir, Duration::from_secs(60)).unwrap();
    // Remove file: within TTL window, cached Arc should still hit without walking disk.
    fs::remove_file(&proto).unwrap();
    let cached = load_registry_cached_with_ttl(&dir, Duration::from_secs(60)).unwrap();
    assert!(Arc::ptr_eq(&first, &cached));

    // Zero TTL (test default) immediately re-walks disk and observes deletion.
    assert!(load_registry_cached(&dir).is_none());
    let _ = fs::remove_dir_all(&dir);
}
