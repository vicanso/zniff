use super::*;

fn seed_json_pair(hub: &Hub, req1: &[u8], res1: &[u8], req2: &[u8], res2: &[u8]) -> (u64, u64) {
    hub.with_session(|s| {
        let id1 = s.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            request_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Env".into(), "staging".into()),
            ],
        });
        s.append_body(id1, Direction::Request, req1);
        s.set_response(
            id1,
            200,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        s.append_body(id1, Direction::Response, res1);
        s.mark_finished(id1);

        let id2 = s.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v2/orders".into(),
            url: "https://api.vicanso.dev/v2/orders".into(),
            request_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Env".into(), "prod".into()),
            ],
        });
        s.append_body(id2, Direction::Request, req2);
        s.set_response(
            id2,
            201,
            vec![("Content-Type".into(), "application/json".into())],
            None,
        );
        s.append_body(id2, Direction::Response, res2);
        s.mark_finished(id2);
        (id1, id2)
    })
}

async fn call_diff_flows(
    hub: Arc<Hub>,
    id: u64,
    base_id: u64,
    target_id: u64,
    scope: &str,
) -> Value {
    call_jsonrpc(
        hub,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "diff_flows",
                "arguments": { "base_id": base_id, "target_id": target_id, "scope": scope }
            }
        }),
    )
    .await
}

#[tokio::test]
async fn mcp_diff_flows_json_paths_handles_reordered_keys_and_nested_mutations() {
    let hub = test_hub();
    // Key-reordered bodies with different URL/headers report identical under scope="json_paths".
    let (id1, id2) = seed_json_pair(
        &hub,
        br#"{"b":2,"a":{"y":true,"x":"ok"}}"#,
        br#"{"items":[{"name":"a","id":1}],"ok":true}"#,
        br#"{"a":{"x":"ok","y":true},"b":2}"#,
        br#"{"ok":true,"items":[{"id":1,"name":"a"}]}"#,
    );
    let same = parse_tool_payload(
        &call_diff_flows(hub.clone(), 400, id1, id2, "json_paths").await["result"],
    );
    assert_eq!(same["scope"], "json_paths");
    assert_eq!(same["identical"], true);
    assert_eq!(same["url"]["skipped"], true);
    assert_eq!(same["request_body"]["changed"], false);
    assert_eq!(same["response_body"]["changed"], false);

    // Nested array/object changes + >200-leaf JSON bypass 200-line cutoff cleanly.
    let mut big_a = serde_json::Map::new();
    let mut big_b = serde_json::Map::new();
    for i in 0..280 {
        let key = format!("field_{i:03}");
        big_a.insert(key.clone(), json!(i));
        big_b.insert(key, json!(if i == 250 { -1 } else { i }));
    }
    let big_a_bytes = serde_json::Value::Object(big_a).to_string().into_bytes();
    let big_b_bytes = serde_json::Value::Object(big_b).to_string().into_bytes();
    let (id3, id4) = seed_json_pair(
        &hub,
        br#"{"meta":{"v":1},"items":[{"id":1},{"id":2,"tags":["old"]}]}"#,
        &big_a_bytes,
        br#"{"items":[{"id":1},{"id":2,"tags":["old","new"]}],"meta":{"v":"1","added":true}}"#,
        &big_b_bytes,
    );
    let diff =
        parse_tool_payload(&call_diff_flows(hub, 401, id3, id4, "json_paths").await["result"]);
    assert_eq!(diff["identical"], false);
    assert_eq!(diff["request_body"]["mode"], "json_paths");
    assert_eq!(diff["request_body"]["added"], 2);
    assert_eq!(diff["request_body"]["mutated"], 1);
    let req_changes = diff["request_body"]["changes"].as_array().unwrap();
    assert!(req_changes.iter().any(|c| c["path"] == "$.items[1].tags[1]"
        && c["kind"] == "add"
        && c["after"] == "\"new\""));
    assert!(req_changes.iter().any(|c| {
        c["path"] == "$.meta.v"
            && c["kind"] == "change"
            && c["before"] == "1"
            && c["after"] == "\"1\""
    }));
    let res_changes = diff["response_body"]["changes"].as_array().unwrap();
    assert_eq!(res_changes.len(), 1);
    assert_eq!(res_changes[0]["path"], "$.field_250");
    assert_eq!(res_changes[0]["after"], "-1");
}

#[tokio::test]
async fn mcp_diff_flows_json_paths_enforces_5000_cap_and_rejects_bad_scope() {
    let hub = test_hub();
    let mut huge = serde_json::Map::new();
    for i in 0..5050 {
        huge.insert(format!("k_{i:04}"), json!(i));
    }
    let huge_bytes = serde_json::Value::Object(huge).to_string().into_bytes();
    let (id1, id2) = seed_json_pair(
        &hub,
        &huge_bytes,
        br#"{"ok":true}"#,
        &huge_bytes,
        b"<html>502</html>",
    );

    let cap = parse_tool_payload(
        &call_diff_flows(hub.clone(), 402, id1, id2, "json_paths").await["result"],
    );
    assert_eq!(cap["request_body"]["truncated"], true);
    assert!(
        cap["request_body"]["notice"]
            .as_str()
            .is_some_and(|n| n.contains("5000"))
    );
    assert_eq!(cap["response_body"]["mode"], "non_json_mismatch");
    assert_eq!(cap["response_body"]["changed"], true);

    let headers_only =
        parse_tool_payload(&call_diff_flows(hub.clone(), 403, id1, id2, "headers").await["result"]);
    assert_eq!(headers_only["scope"], "headers");
    assert_eq!(headers_only["request_body"]["skipped"], true);
    assert_eq!(headers_only["response_body"]["skipped"], true);

    let bad_res = call_diff_flows(hub, 404, id1, id2, "bogus").await;
    assert_eq!(bad_res["result"]["isError"], true);
}
