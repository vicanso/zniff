//! End-to-end integration tests across live HTTP proxy forwarding, `zniff.flows.*`
//! cross-flow state correlation, `respondWith` short-circuiting, fail-open behavior,
//! zero unmatched-traffic script overhead, and MCP script-hook tools.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::ca::Ca;
use crate::mcp;
use crate::proxy::{self, HubDesktopExt, new_desktop_hub};
use crate::script_spec::{ScriptConfig, ScriptInspectLookup};
use crate::script_store::save_script_file;

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("zniff-e2e-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("mkdir");
        Self { path }
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

async fn send_proxy_request(proxy_addr: std::net::SocketAddr, req: &str) -> String {
    let mut sock = TcpStream::connect(proxy_addr).await.unwrap();
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    sock.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

/// Reads a complete HTTP/1.x request head and `Content-Length` body across TCP splits.
async fn read_http_request(sock: &mut TcpStream) -> String {
    const MAX_BYTES: usize = 1024 * 1024;
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut expected_total: Option<usize> = None;

    while buf.len() < MAX_BYTES && expected_total.is_none_or(|total| buf.len() < total) {
        let Ok(n) = sock.read(&mut chunk).await else {
            break;
        };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if expected_total.is_some() {
            continue;
        }
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_end = pos + 4;
            let content_len = std::str::from_utf8(&buf[..head_end])
                .ok()
                .and_then(|head| {
                    head.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        if name.trim().eq_ignore_ascii_case("content-length") {
                            value.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or(0);
            expected_total = Some(head_end.saturating_add(content_len));
        }
    }

    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn live_proxy_hook_correlates_prior_flow_mutates_and_short_circuits_with_zero_unmatched_cost()
{
    let dir = ScratchDir::new("proxy");
    let ca = Arc::new(Ca::open(&dir.path).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());

    let origin_hits = Arc::new(AtomicUsize::new(0));
    let origin_hits_bg = Arc::clone(&origin_hits);
    let last_origin_seen = Arc::new(std::sync::Mutex::new(String::new()));
    let last_origin_bg = Arc::clone(&last_origin_seen);

    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let hits = Arc::clone(&origin_hits_bg);
            let seen = Arc::clone(&last_origin_bg);
            tokio::spawn(async move {
                let raw = read_http_request(&mut sock).await;
                hits.fetch_add(1, Ordering::Relaxed);
                *seen.lock().unwrap() = raw.clone();

                let resp = if raw.starts_with("POST http://login.vicanso.dev/auth ")
                    || raw.starts_with("POST /auth ")
                {
                    let body = r#"{"login":"ok"}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nX-Session-Key: secret-key-99\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else if raw.contains("Host: cdn.vicanso.dev") || raw.contains("/ping") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong"
                        .to_string()
                } else {
                    let body = r#"{"origin":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    save_script_file(
        &dir.path,
        "biz.tsx",
        r#"
export const meta = {
  match: "api.vicanso.dev/v1",
  timeoutMs: 500,
};

export function onRequest(ctx) {
  if (ctx.path === "/v1/mock") {
    return {
      respondWith: {
        status: 202,
        headers: [["X-Short-Circuit", "true"]],
        body: { mocked: true, env: ctx.vars.env },
      },
      comment: "short-circuit-mock",
    };
  }
  for (const id of zniff.flows.ids("host:login.vicanso.dev 200", 5)) {
    const key = zniff.flows.responseHeader(id, "x-session-key");
    if (key) {
      const mac = zniff.crypto.hmacSha256(zniff.codec.utf8Encode(key), ctx.body);
      return {
        method: "PUT",
        headers: [...ctx.headers, ["X-Session-Hmac", zniff.codec.hexEncode(mac)]],
        body: zniff.codec.utf8Encode("mutated-body"),
        comment: "signed-from-login",
      };
    }
  }
}

export function onResponse(ctx) {
  return {
    status: 201,
    headers: [...ctx.headers, ["X-Post-Script", "done"]],
    body: JSON.stringify({ wrapped: JSON.parse(zniff.codec.utf8Decode(ctx.body)), env: ctx.vars.env }),
  };
}
"#,
    )
    .unwrap();

    // Rules no longer need or accept `hook @biz`; Script Interceptor matches via `meta.match`.
    assert!(crate::rules::parse_rules("hook api.vicanso.dev/v1 @biz both").is_empty());
    hub.set_rules(&format!(
        "resolve login.vicanso.dev {origin_addr}\n\
         resolve api.vicanso.dev {origin_addr}\n\
         resolve cdn.vicanso.dev {origin_addr}\n"
    ));
    hub.set_scripts(&[ScriptConfig {
        id: "biz".into(),
        enabled: true,
        vars: BTreeMap::from([("env".into(), "qa".into())]),
    }]);
    hub.set_rules_enabled(true);

    let listener = proxy::listen().await.unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    proxy::spawn_test_serve(listener, Arc::clone(&hub));

    // 1) Unmatched traffic (cdn.vicanso.dev) bypasses scripts cleanly.
    let cdn_resp = send_proxy_request(
        proxy_addr,
        "GET http://cdn.vicanso.dev/ping HTTP/1.1\r\nHost: cdn.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(cdn_resp.ends_with("pong"), "{cdn_resp}");
    assert!(!cdn_resp.contains("X-Post-Script"), "{cdn_resp}");

    // 2) Login request seeds x-session-key in session without interceptors running.
    let login_resp = send_proxy_request(
        proxy_addr,
        "POST http://login.vicanso.dev/auth HTTP/1.1\r\nHost: login.vicanso.dev\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert!(login_resp.contains("secret-key-99"), "{login_resp}");
    assert!(!login_resp.contains("X-Post-Script"), "{login_resp}");

    // 3) Matched request to api.vicanso.dev/v1/data triggers onRequest + onResponse.
    let hits_before_api = origin_hits.load(Ordering::Relaxed);
    let api_resp = send_proxy_request(
        proxy_addr,
        "POST http://api.vicanso.dev/v1/data HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
    )
    .await;
    assert!(api_resp.starts_with("HTTP/1.1 201 Created"), "{api_resp}");
    assert!(api_resp.contains("X-Post-Script: done"), "{api_resp}");
    assert!(api_resp.contains(r#""origin":true"#), "{api_resp}");
    assert!(api_resp.contains(r#""env":"qa""#), "{api_resp}");
    assert_eq!(origin_hits.load(Ordering::Relaxed), hits_before_api + 1);
    let upstream_raw = last_origin_seen.lock().unwrap().clone();
    assert!(upstream_raw.starts_with("PUT "), "{upstream_raw}");
    assert!(
        upstream_raw
            .to_ascii_lowercase()
            .contains("x-session-hmac:"),
        "{upstream_raw}"
    );
    assert!(upstream_raw.ends_with("mutated-body"), "{upstream_raw}");

    // 4) Short-circuit respondWith on api.vicanso.dev/v1/mock must NOT hit origin.
    let hits_before_mock = origin_hits.load(Ordering::Relaxed);
    let mock_resp = send_proxy_request(
        proxy_addr,
        "GET http://api.vicanso.dev/v1/mock HTTP/1.1\r\nHost: api.vicanso.dev\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert_eq!(origin_hits.load(Ordering::Relaxed), hits_before_mock);
    assert!(
        mock_resp.starts_with("HTTP/1.1 202 Accepted"),
        "{mock_resp}"
    );
    assert!(mock_resp.contains("X-Short-Circuit: true"), "{mock_resp}");
    assert!(mock_resp.contains(r#""mocked":true"#), "{mock_resp}");

    let flows = hub.with_session(|s| s.flows());
    let cdn_flow = flows.iter().find(|f| f.path == "/ping").unwrap();
    assert!(cdn_flow.comment.is_empty(), "{}", cdn_flow.comment);
    let login_flow = flows.iter().find(|f| f.path == "/auth").unwrap();
    assert!(login_flow.comment.is_empty(), "{}", login_flow.comment);
    let api_flow = flows.iter().find(|f| f.path == "/v1/data").unwrap();
    assert_eq!(api_flow.method, "PUT");
    assert!(
        api_flow.comment.contains("signed-from-login"),
        "{}",
        api_flow.comment
    );
    let mock_flow = flows.iter().find(|f| f.path == "/v1/mock").unwrap();
    assert_eq!(mock_flow.status, Some(202));
    assert!(mock_flow.comment.contains("short-circuit-mock"));
}

#[tokio::test]
async fn mcp_list_and_run_scripts_annotates_flows() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = ScratchDir::new("mcp");
    let ca = Arc::new(Ca::open(&dir.path).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());

    // Leave legacy hooks/ untouched to confirm legacy_hooks_present detection.
    let legacy_dir = dir.path.join("hooks");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    std::fs::write(legacy_dir.join("legacy.tsx"), "// legacy").unwrap();

    save_script_file(
        &dir.path,
        "audit.tsx",
        r#"
import type { ActionContext, ScriptMeta } from "zniff/script";
import { Section, Badge, KeyValue } from "zniff/script";

export const meta: ScriptMeta = {
  name: "Audit API",
  match: "api.vicanso.dev/v1",
  timeoutMs: 500,
};

export function onAction(ctx: ActionContext) {
  const ids = zniff.flows.ids(ctx.filter);
  for (const id of ids) {
    zniff.flows.setComment(id, `mcp-audited:${ctx.vars.tag ?? "default"}`);
  }
  return {
    summary: `audited ${ids.length}`,
    view: (
      <Section title="MCP Audit">
        <Badge tone="ok">{String(ids.length)}</Badge>
        <KeyValue label="First" value={String(ctx.flowIds?.[0] ?? ctx.selectedId ?? 0)} />
      </Section>
    ),
  };
}
"#,
    )
    .unwrap();
    save_script_file(
        &dir.path,
        "passive-only.tsx",
        r#"
export const meta = { name: "Passive", match: "*.vicanso.dev" };
export function inspect() { return {}; }
"#,
    )
    .unwrap();
    hub.set_scripts(&[ScriptConfig {
        id: "audit".into(),
        enabled: true,
        vars: BTreeMap::from([("tag".into(), "init".into())]),
    }]);

    let flow_id = hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/users".into(),
        url: "https://api.vicanso.dev/v1/users".into(),
        request_headers: vec![],
    });
    hub.mark_finished(flow_id);

    let list_req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "list_scripts", "arguments": {} }
    }))
    .unwrap();
    let list_raw = mcp::handle_http_jsonrpc(Arc::clone(&hub), &list_req)
        .await
        .unwrap();
    let list_json: Value = serde_json::from_slice(&list_raw).unwrap();
    let list_text = list_json["result"]["content"][0]["text"].as_str().unwrap();
    let list_payload: Value = serde_json::from_str(list_text).unwrap();
    assert_eq!(list_payload["count"], 2);
    assert_eq!(list_payload["legacy_hooks_present"], true);
    assert!(
        list_payload["dts_file"]
            .as_str()
            .unwrap()
            .ends_with("zniff-script.d.ts")
    );
    assert_eq!(list_payload["scripts"][0]["id"], "audit");
    assert_eq!(list_payload["scripts"][0]["name"], "Audit API");
    assert_eq!(list_payload["scripts"][0]["roles"], json!(["action"]));
    assert_eq!(
        list_payload["scripts"][0]["match"],
        json!(["api.vicanso.dev/v1"])
    );
    assert_eq!(list_payload["scripts"][0]["timeout_ms"], 500);
    assert!(dir.path.join("scripts/zniff-script.d.ts").is_file());
    assert!(legacy_dir.join("legacy.tsx").is_file());

    let run_bytes = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "run_script",
            "arguments": {
                "id": "audit",
                "filter": "host:api.vicanso.dev",
                "flow_ids": [flow_id],
                "vars": { "tag": "live" }
            }
        }
    }))
    .unwrap();
    let run_raw = mcp::handle_http_jsonrpc(Arc::clone(&hub), &run_bytes)
        .await
        .unwrap();
    let run_json: Value = serde_json::from_slice(&run_raw).unwrap();
    let run_text = run_json["result"]["content"][0]["text"].as_str().unwrap();
    let run_payload: Value = serde_json::from_str(run_text).unwrap();
    assert_eq!(run_payload["ok"], true);
    assert_eq!(run_payload["script_id"], "audit");
    assert_eq!(run_payload["summary"], "audited 1");
    assert_eq!(run_payload["view"][0]["title"], "MCP Audit");
    assert!(run_payload.get("cards").is_none());

    hub.with_session(|s| {
        assert_eq!(s.get(flow_id).unwrap().comment, "mcp-audited:live");
    });

    // Running a non-Action script returns an explicit error.
    let err_bytes = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {
            "name": "run_script",
            "arguments": { "id": "passive-only" }
        }
    }))
    .unwrap();
    let err_raw = mcp::handle_http_jsonrpc(Arc::clone(&hub), &err_bytes)
        .await
        .unwrap();
    let err_json: Value = serde_json::from_slice(&err_raw).unwrap();
    assert_eq!(err_json["result"]["isError"], true);
    assert!(
        err_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("onAction")
    );
}

#[tokio::test]
async fn live_proxy_webhook_then_interceptor_and_rules_off_preserves_readonly_inspect() {
    use std::net::{IpAddr, Ipv4Addr};

    // Guard zero Flow struct bloat invariant explicitly.
    assert!(
        std::mem::size_of::<crate::session::Flow>() <= 768,
        "Flow struct grew unexpectedly: {} bytes",
        std::mem::size_of::<crate::session::Flow>()
    );

    let dir = ScratchDir::new("views-web");
    let ca = Arc::new(Ca::open(&dir.path).unwrap());
    let hub = Arc::new(new_desktop_hub(ca).unwrap());

    let origin_seen = Arc::new(std::sync::Mutex::new(String::new()));
    let origin_seen_bg = Arc::clone(&origin_seen);
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin_addr = origin.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = origin.accept().await {
            let seen = Arc::clone(&origin_seen_bg);
            tokio::spawn(async move {
                *seen.lock().unwrap() = read_http_request(&mut sock).await;
                let resp_body = r#"{"upstream":"ok","tag":"vicanso"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    // Loopback HTTP webhook server verifies Rules/Webhook runs BEFORE Script Interceptor.
    let webhook_hits = Arc::new(AtomicUsize::new(0));
    let webhook_hits_bg = Arc::clone(&webhook_hits);
    let wh_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wh_port = wh_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = wh_listener.accept().await {
            let hits = Arc::clone(&webhook_hits_bg);
            tokio::spawn(async move {
                let raw = read_http_request(&mut sock).await;
                let req_body = raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
                let parsed: Value = serde_json::from_str(req_body).unwrap_or(Value::Null);
                let mut hdrs = parsed["headers"].as_array().cloned().unwrap_or_default();
                hdrs.push(json!(["X-Webhook-First", "from-webhook"]));
                hits.fetch_add(1, Ordering::Relaxed);
                let body = json!({
                    "headers": hdrs,
                    "comment": "webhook-ran",
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    save_script_file(
        &dir.path,
        "live-mut.tsx",
        r#"
import type { RequestContext, ResponseContext, InspectContext, ScriptMeta } from "zniff/script";
import { Section, KeyValue, Badge, Callout } from "zniff/script";

export const meta: ScriptMeta = {
  name: "Live Pipeline",
  match: "api.vicanso.dev/v1",
  timeoutMs: 500,
};

export function onRequest(ctx: RequestContext) {
  const fromWebhook = ctx.header("x-webhook-first") ?? "missing";
  return {
    query: { drop: null, token: "xyz" },
    setHeaders: { authorization: "Bearer secret", "x-remove": null },
    json: { ok: true, count: ctx.query.length, webhookSeen: fromWebhook },
    // Pure Interceptor: visual views on onRequest must never populate flow views.
    view: <Badge tone="warn">MUST-NOT-COLLECT</Badge>,
  };
}

export function onResponse(ctx: ResponseContext) {
  return {
    setHeaders: { "X-Res-Script": "applied" },
    json: { wrapped: ctx.json(), tag: "vicanso" },
    view: <Badge tone="warn">MUST-NOT-COLLECT-RES</Badge>,
  };
}

export function inspect(ctx: InspectContext) {
  return {
    overview: {
      view: <Callout tone="accent" title="Inspect Overview">{`${ctx.method}:${ctx.res.status ?? 0}`}</Callout>,
    },
    request: {
      view: (
        <Section title="Req Slot">
          <KeyValue label="Host" value={ctx.host} copyValue={ctx.host} />
        </Section>
      ),
    },
    response: {
      view: <Badge tone="ok" setFilter="host:api.vicanso.dev">RES-SLOT</Badge>,
    },
  };
}
"#,
    )
    .unwrap();

    hub.set_rules(&format!(
        "resolve api.vicanso.dev {origin_addr}\n\
         webhook api.vicanso.dev/v1 http://127.0.0.1:{wh_port}/req req timeout=500ms\n"
    ));
    hub.set_scripts(&[ScriptConfig {
        id: "live-mut".into(),
        enabled: true,
        vars: BTreeMap::new(),
    }]);
    hub.set_rules_enabled(true);

    let listener = proxy::listen().await.unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    proxy::spawn_test_serve(listener, Arc::clone(&hub));

    let resp = send_proxy_request(
        proxy_addr,
        "POST http://api.vicanso.dev/v1/orders?drop=1&keep=yes HTTP/1.1\r\nHost: api.vicanso.dev\r\nX-Remove: gone\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert!(resp.contains("X-Res-Script: applied"), "{resp}");
    assert!(resp.contains(r#""tag":"vicanso""#), "{resp}");
    assert_eq!(webhook_hits.load(Ordering::Relaxed), 1);

    let upstream_raw = origin_seen.lock().unwrap().clone();
    assert!(
        upstream_raw.contains("keep=yes&token=xyz"),
        "{upstream_raw}"
    );
    assert!(!upstream_raw.contains("drop=1"), "{upstream_raw}");
    assert!(!upstream_raw.contains("X-Remove"), "{upstream_raw}");
    assert!(
        upstream_raw
            .to_ascii_lowercase()
            .contains("authorization: bearer secret"),
        "{upstream_raw}"
    );
    assert!(
        upstream_raw.contains(r#""webhookSeen":"from-webhook""#),
        "Script Interceptor must see header added earlier by Webhook: {upstream_raw}"
    );

    let flow_id = hub.with_session(|s| s.iter().next().unwrap().id);
    let flow_1 = hub.with_session(|s| s.hydrated(flow_id)).unwrap();
    let flow_1_inspect = hub
        .inspect_flow_for_web(&flow_1)
        .await
        .expect("flow_1 inspect(ctx) cards should populate");
    let flow_1_inspect_json = serde_json::to_string(&flow_1_inspect).unwrap();
    assert!(
        !flow_1_inspect_json.contains("MUST-NOT-COLLECT"),
        "pure Interceptor must never collect visual cards: {flow_1_inspect_json}"
    );

    // Turning rules_enabled = false disables BOTH Webhook and Script Interceptor on live traffic,
    // while read-only whole-flow inspect(ctx) MUST still work on existing, offline, and /api/flows/{id} flows!
    // Use origin as upstream proxy fallback once `resolve` rules are also disabled.
    hub.set_upstream(&origin_addr.to_string());
    hub.set_rules_enabled(false);
    let wh_before_off = webhook_hits.load(Ordering::Relaxed);
    let passthrough_resp = send_proxy_request(
        proxy_addr,
        "POST http://api.vicanso.dev/v1/orders?raw=1 HTTP/1.1\r\nHost: api.vicanso.dev\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    )
    .await;
    assert_eq!(webhook_hits.load(Ordering::Relaxed), wh_before_off);
    assert!(
        passthrough_resp.contains(r#""upstream":"ok""#),
        "{passthrough_resp}"
    );
    assert!(
        !passthrough_resp.contains("X-Res-Script"),
        "{passthrough_resp}"
    );
    let second_origin = origin_seen.lock().unwrap().clone();
    assert!(
        second_origin.contains("/v1/orders?raw=1"),
        "{second_origin}"
    );
    assert!(
        !second_origin.contains("from-webhook"),
        "rules_enabled=false must skip both Webhook and Interceptor: {second_origin}"
    );

    // Offline imported HAR / non-live flow still inspected cleanly via desktop inspect_flow_scripts even with rules_enabled=false.
    let offline_id = hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/imported-har".into(),
        url: "https://api.vicanso.dev/v1/imported-har".into(),
        request_headers: vec![],
    });
    hub.set_response_for_test(offline_id, 204, vec![]);
    hub.mark_finished(offline_id);

    let offline_flow = hub.with_session(|s| s.hydrated(offline_id)).unwrap();
    let rev_before = hub.preview_rev();
    let first_lookup = hub.inspect_flow_scripts(&offline_flow);
    assert!(matches!(first_lookup, Some(ScriptInspectLookup::Pending)));
    for _ in 0..80 {
        if hub.preview_rev() > rev_before
            && matches!(
                hub.inspect_flow_scripts(&offline_flow),
                Some(ScriptInspectLookup::Ready(_))
            )
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let Some(ScriptInspectLookup::Ready(offline_inspect)) = hub.inspect_flow_scripts(&offline_flow)
    else {
        panic!("offline inspect(ctx) did not become Ready while rules_enabled=false");
    };
    assert_eq!(offline_inspect.overview.len(), 1);
    assert_eq!(offline_inspect.request.len(), 1);
    assert_eq!(offline_inspect.response.len(), 1);

    // Web console /api/flows/{id} returns whole-flow `"inspect": { overview, request, response }` even with rules_enabled=false!
    let server = crate::web::WebServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&hub),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        proxy_addr.port(),
    )
    .unwrap();
    let web_addr = server.addr();
    let web_resp = send_proxy_request(
        web_addr,
        &format!(
            "GET /api/flows/{flow_id} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    let body_json: Value =
        serde_json::from_str(web_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    let serialized_inspect = body_json["inspect"].to_string();
    assert!(
        !serialized_inspect.contains("MUST-NOT-COLLECT"),
        "web /api/flows inspect must never include Interceptor views: {serialized_inspect}"
    );
    assert_eq!(
        body_json["inspect"]["overview"][0]["title"],
        "Inspect Overview"
    );
    assert_eq!(body_json["inspect"]["request"][0]["title"], "Req Slot");
    assert_eq!(body_json["inspect"]["response"][0]["text"], "RES-SLOT");
    assert!(
        body_json["response_body"]
            .as_str()
            .unwrap()
            .contains("vicanso")
    );

    drop(server);
}
