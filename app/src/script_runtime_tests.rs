use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use super::*;
use crate::ca::Ca;
use crate::hook_view_spec::{HookViewAction, PreviewCardNode, PreviewTone};
use crate::proxy::{Hub, HubDesktopExt, new_desktop_hub};
use crate::script_spec::ScriptConfig;
use crate::script_store::{
    reset_script_circuit_for_file, resolve_script_by_id, save_script_file, scripts_dir,
};
use crate::session::{Direction, FlowDraft, Protocol};

struct TempScriptsDir {
    path: PathBuf,
}

impl TempScriptsDir {
    fn new(tag: &str) -> Self {
        let nanos = crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "zniff-script-rt-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp scripts dir");
        Self { path }
    }

    fn write_script(&self, file_name: &str, source: &str) {
        save_script_file(&self.path, file_name, source).expect("write script");
    }
}

impl Drop for TempScriptsDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn open_test_hub(dir: &Path) -> Arc<Hub> {
    let ca = Arc::new(Ca::open(dir).expect("open ca"));
    Arc::new(new_desktop_hub(ca).expect("hub"))
}

fn record_sample_flow(
    hub: &Hub,
    host: &str,
    path: &str,
    token: &str,
    req_body: &[u8],
    res_body: &[u8],
) -> u64 {
    let id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: host.into(),
        path: path.into(),
        url: format!("https://{host}{path}"),
        request_headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Trace".into(), format!("trace-{host}")),
            ("X-Empty".into(), String::new()),
        ],
    });
    hub.append_body_bytes_for_test(id, Direction::Request, req_body);
    hub.set_response_for_test(
        id,
        200,
        vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Session-Key".into(), token.into()),
        ],
    );
    hub.append_body_bytes_for_test(id, Direction::Response, res_body);
    hub.mark_finished(id);
    id
}

#[tokio::test]
async fn case_insensitive_header_lookup_across_request_response_and_inspect() {
    let dir = TempScriptsDir::new("headers");
    let hub = open_test_hub(&dir.path);

    dir.write_script(
        "hdrs.tsx",
        r#"
import type { RequestContext, ResponseContext, InspectContext, ScriptMeta } from "zniff/script";

export const meta: ScriptMeta = {
  match: "api.vicanso.dev",
};

export function onRequest(ctx: RequestContext) {
  const probe = [
    ctx.header("X-API-KEY"),
    ctx.header("  x-api-key "),
    ctx.header("x-empty"),
    ctx.header("x-missing"),
    ctx.header(""),
  ];
  return {
    comment: JSON.stringify(probe),
  };
}

export function onResponse(ctx: ResponseContext) {
  const probe = [
    ctx.header("content-type"),
    ctx.header("X-RATE-LIMIT"),
    ctx.header("missing"),
  ];
  return {
    comment: JSON.stringify(probe),
  };
}

export function inspect(ctx: InspectContext) {
  const probe = {
    reqTrace: ctx.req.header("x-trace"),
    reqEmpty: ctx.req.header("X-EMPTY"),
    reqMissing: ctx.req.header("nope"),
    resKey: ctx.res.header("x-session-key"),
    resCt: ctx.res.header("CONTENT-TYPE"),
    resMissing: ctx.res.header("nope"),
  };
  return {
    overview: {
      view: <KeyValue label="HeaderProbe" value={JSON.stringify(probe)} />,
    },
  };
}
"#,
    );

    let resolved = resolve_script_by_id(&dir.path, &[], "hdrs").expect("resolve hdrs");
    let req_out = eval_request_script_async(
        hub.hook_session_host(),
        resolved.clone(),
        ScriptRequestInput {
            flow_id: 1,
            method: "POST".into(),
            scheme: "https".into(),
            host: "api.vicanso.dev".into(),
            url: "https://api.vicanso.dev/v1/auth".into(),
            path: "/v1/auth".into(),
            headers: vec![
                ("X-Api-Key".into(), "secret-1".into()),
                ("X-Empty".into(), String::new()),
            ],
            body: Vec::new(),
        },
    )
    .await
    .expect("onRequest header probe");
    match req_out {
        ScriptRequestOutcome::Pass { comment } => {
            assert_eq!(
                comment.as_deref(),
                Some(r#"["secret-1","secret-1","",null,null]"#)
            );
        }
        other => panic!("expected Pass, got {other:?}"),
    }

    let res_out = eval_response_script_async(
        hub.hook_session_host(),
        resolved.clone(),
        ScriptResponseInput {
            flow_id: 1,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/auth".into(),
            url: "https://api.vicanso.dev/v1/auth".into(),
            status: 200,
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Rate-Limit".into(), "42".into()),
            ],
            body: Vec::new(),
        },
    )
    .await
    .expect("onResponse header probe");
    assert_eq!(
        res_out.comment.as_deref(),
        Some(r#"["application/json","42",null]"#)
    );

    let inspect_out = eval_inspect_script_async(
        hub.hook_session_host(),
        resolved,
        Arc::new(ScriptInspectInput {
            flow_id: 1,
            protocol: "HTTP/1.1".into(),
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/auth".into(),
            url: "https://api.vicanso.dev/v1/auth".into(),
            status: Some(200),
            error: None,
            elapsed_ms: Some(15),
            req_headers: vec![
                ("X-Trace".into(), "tr-9".into()),
                ("X-Empty".into(), String::new()),
            ],
            req_body: Vec::new(),
            res_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Session-Key".into(), "sess-7".into()),
            ],
            res_body: Vec::new(),
        }),
    )
    .await
    .expect("inspect header probe");
    assert!(matches!(
        &inspect_out.overview[0],
        PreviewCardNode::KeyValue { label, value, .. }
            if label == "HeaderProbe"
            && value == r#"{"reqTrace":"tr-9","reqEmpty":"","reqMissing":null,"resKey":"sess-7","resCt":"application/json","resMissing":null}"#
    ));
}

#[tokio::test]
async fn single_pass_whole_flow_inspect_populates_all_slots_and_rejects_cards_alias() {
    let dir = TempScriptsDir::new("inspect");
    let hub = open_test_hub(&dir.path);
    let flow_id = record_sample_flow(
        &hub,
        "api.vicanso.dev",
        "/v1/orders?page=3",
        "tok-vicanso",
        br#"{"orderId":"ord-88"}"#,
        br#"{"state":"paid","total":199}"#,
    );

    // 1) Primary whole-flow inspector populates all 3 slots in ONE invocation.
    dir.write_script(
        "orders.tsx",
        r#"
import type { InspectContext, InspectResult, ScriptMeta } from "zniff/script";
import { Section, KeyValue, Badge, Code, Tabs, Tab, Table } from "zniff/script";

export const meta: ScriptMeta = {
  name: "Orders Inspector",
  match: "*.vicanso.dev/v1",
};

export function inspect(ctx: InspectContext): InspectResult {
  // Record invocation count onto the flow comment to prove inspect(ctx) runs strictly once.
  const prev = zniff.flows.info(ctx.id)?.comment ?? "";
  zniff.flows.setComment(ctx.id, (prev ? prev + "|" : "") + "inspect-call");

  const reqJson = ctx.req.json<{ orderId?: string }>();
  const resJson = ctx.res.json<{ state?: string; total?: number }>();
  const showConditional = false;
  return {
    overview: {
      view: (
        <Section title="Flow Summary" selectFlowId={ctx.id}>
          <Badge tone="ok">{`${ctx.protocol}:${ctx.res.status ?? 0}`}</Badge>
          <KeyValue label="Order" value={`${reqJson?.orderId ?? "?"}->${resJson?.state ?? "?"}`} />
          <KeyValue label="Env" value={ctx.vars.env ?? "none"} />
        </Section>
      ),
    },
    request: {
      view: [
        showConditional && <Badge tone="warn">Hidden</Badge>,
        <Code language="json" code={JSON.stringify({ q: ctx.query, trace: ctx.req.header("x-trace"), ct: ctx.req.contentType })} />,
      ],
    },
    response: {
      view: (
        <Tabs>
          <Tab label="Order">
            <Table columns={["Key", "Val"]} rows={[["State", resJson?.state], ["Total", resJson?.total]]} />
          </Tab>
        </Tabs>
      ),
    },
  };
}
"#,
    );

    // 2) Legacy `cards` must NEVER be accepted by InspectResult.
    dir.write_script(
        "legacy-cards.tsx",
        r#"
export const meta = { match: "*.vicanso.dev" };
export function inspect() {
  return {
    cards: <Badge tone="warn">LEGACY-TOP</Badge>,
    overview: { cards: <Badge tone="warn">LEGACY-SLOT</Badge> },
  };
}
"#,
    );

    // 3) Unmatched host script should not run for api.vicanso.dev.
    dir.write_script(
        "other-host.tsx",
        r#"
export const meta = { match: "other.vicanso.dev" };
export function inspect() {
  return { overview: { view: <Badge tone="danger">WRONG-HOST</Badge> } };
}
"#,
    );

    // 4) Disabled script should not run.
    dir.write_script(
        "disabled-insp.tsx",
        r#"
export const meta = { match: "*.vicanso.dev" };
export function inspect() {
  return { overview: { view: <Badge tone="danger">DISABLED</Badge> } };
}
"#,
    );

    let configured = vec![
        ScriptConfig {
            id: "orders".into(),
            enabled: true,
            vars: BTreeMap::from([("env".into(), "prod".into())]),
        },
        ScriptConfig {
            id: "legacy-cards".into(),
            enabled: true,
            vars: BTreeMap::new(),
        },
        ScriptConfig {
            id: "other-host".into(),
            enabled: true,
            vars: BTreeMap::new(),
        },
        ScriptConfig {
            id: "disabled-insp".into(),
            enabled: false,
            vars: BTreeMap::new(),
        },
    ];

    let input = hub.with_session(|s| {
        let f = s.get(flow_id).unwrap();
        ScriptInspectInput {
            flow_id,
            protocol: f.protocol.label().to_string(),
            method: f.method.clone(),
            host: f.host.clone(),
            path: f.path.clone(),
            url: f.url.clone(),
            status: f.status,
            error: f.error.clone(),
            elapsed_ms: f.elapsed_ms(),
            req_headers: f.request_headers.clone(),
            req_body: f.request_body.clone(),
            res_headers: f.response_headers.clone(),
            res_body: f.response_body.clone(),
        }
    });

    let combined = eval_matching_inspectors_async(
        &dir.path,
        &configured,
        hub.hook_session_host(),
        input.clone(),
    )
    .await;

    // Single pass verified by exact comment counter.
    hub.with_session(|s| {
        assert_eq!(s.get(flow_id).unwrap().comment, "inspect-call");
    });

    assert_eq!(combined.overview.len(), 1);
    assert!(matches!(
        &combined.overview[0],
        PreviewCardNode::Section { title, children, action: HookViewAction { select_flow_id: Some(id), .. } }
            if title == "Flow Summary" && *id == flow_id && children.len() == 3
    ));
    assert_eq!(combined.request.len(), 1);
    assert!(
        matches!(&combined.request[0], PreviewCardNode::Code { code, .. } if code.contains("trace-api.vicanso.dev"))
    );
    assert_eq!(combined.response.len(), 1);
    assert!(matches!(&combined.response[0], PreviewCardNode::Tabs { items } if items.len() == 1));

    // Confirm legacy `cards` yields empty InspectResult directly.
    let legacy_res = eval_inspect_script_async(
        hub.hook_session_host(),
        resolve_script_by_id(&dir.path, &configured, "legacy-cards").unwrap(),
        Arc::new(input.clone()),
    )
    .await
    .expect("legacy cards script evaluates without panic");
    assert!(legacy_res.is_empty());

    // Passing a raw JSX node instead of `{ view }` in a slot returns an explicit error,
    // which eval_matching_inspectors_async surfaces as a danger Callout in overview.
    dir.write_script(
        "bad-slot.tsx",
        r#"
export const meta = { match: "*.vicanso.dev" };
export function inspect() {
  return { overview: <Badge tone="warn">DirectNode</Badge> };
}
"#,
    );
    let err_res = eval_inspect_script_async(
        hub.hook_session_host(),
        resolve_script_by_id(&dir.path, &configured, "bad-slot").unwrap(),
        Arc::new(input.clone()),
    )
    .await;
    assert!(err_res.is_err());

    let with_err =
        eval_matching_inspectors_async(&dir.path, &configured, hub.hook_session_host(), input)
            .await;
    assert!(with_err.overview.iter().any(|node| matches!(
        node,
        PreviewCardNode::Section { title, children, .. }
            if title == "Script error (bad-slot)"
            && matches!(&children[0], PreviewCardNode::Callout { tone: PreviewTone::Danger, .. })
    )));
}

#[tokio::test]
async fn pure_interceptor_mutates_and_short_circuits_without_visual_views() {
    let dir = TempScriptsDir::new("interceptor");
    let hub = open_test_hub(&dir.path);

    dir.write_script(
        "rewrite.tsx",
        r#"
import type { RequestContext, RequestResult, ScriptMeta } from "zniff/script";

export const meta: ScriptMeta = {
  name: "API Mutator",
  match: "api.vicanso.dev/v1",
  timeoutMs: 120,
};

// Unexported helper must NEVER execute as an Interceptor export.
function onResponse() {
  throw new Error("unexported onResponse must not execute");
}

export function onRequest(ctx: RequestContext): RequestResult {
  if (ctx.path.startsWith("/v1/mock")) {
    return {
      respondWith: {
        status: 201,
        setHeaders: { "X-Mock": "true" },
        form: { ok: "yes", token: ctx.header("authorization") ?? "" },
      },
      comment: "short-circuited",
    };
  }
  const incoming = ctx.json<{ item?: string }>();
  return {
    method: "put",
    query: { page: 2, drop_q: null },
    setHeaders: { "x-token": ctx.vars.token ?? "none", "x-drop": null },
    json: { item: incoming?.item ?? "missing", env: ctx.vars.env ?? "local" },
    comment: "mutated-req",
    // Extra properties like `view` must NOT be collected by pure Interceptors.
    view: <Badge tone="warn">IGNORED</Badge>,
  } as RequestResult;
}
"#,
    );

    dir.write_script(
        "res-patch.tsx",
        r#"
import type { ResponseContext, ResponseResult, ScriptMeta } from "zniff/script";

export const meta: ScriptMeta = { match: "api.vicanso.dev" };

export function onResponse(ctx: ResponseContext): ResponseResult {
  const parsed = ctx.json<{ ok?: boolean }>();
  return {
    status: 202,
    setHeaders: { "X-Upstream": ctx.header("server") ?? "unknown" },
    json: { ok: Boolean(parsed?.ok), wrapped: true },
    comment: "mutated-res",
  };
}
"#,
    );

    let cfg = vec![ScriptConfig {
        id: "rewrite".into(),
        enabled: true,
        vars: BTreeMap::from([
            ("token".into(), "vicanso-secret".into()),
            ("env".into(), "staging".into()),
        ]),
    }];

    let rewrite = resolve_script_by_id(&dir.path, &cfg, "rewrite").unwrap();
    assert!(rewrite.exports.on_request);
    assert!(!rewrite.exports.on_response);

    // 1. Mutate onRequest + confirm unexported onResponse is skipped (no error / no mutation).
    let noop_res = eval_response_script_async(
        hub.hook_session_host(),
        rewrite.clone(),
        ScriptResponseInput {
            flow_id: 10,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            status: 200,
            headers: vec![],
            body: Vec::new(),
        },
    )
    .await
    .expect("noop response interceptor");
    assert!(noop_res.status.is_none());
    assert!(noop_res.comment.is_none());

    let req_mut = eval_request_script_async(
        hub.hook_session_host(),
        rewrite.clone(),
        ScriptRequestInput {
            flow_id: 10,
            method: "POST".into(),
            scheme: "https".into(),
            host: "api.vicanso.dev".into(),
            url: "https://api.vicanso.dev/v1/orders?drop_q=1&keep=yes".into(),
            path: "/v1/orders?drop_q=1&keep=yes".into(),
            headers: vec![
                ("Content-Type".into(), "text/plain".into()),
                ("X-Drop".into(), "remove-me".into()),
            ],
            body: br#"{"item":"book"}"#.to_vec(),
        },
    )
    .await
    .expect("mutate request");
    match req_mut {
        ScriptRequestOutcome::Mutate {
            method,
            path,
            headers,
            body,
            comment,
        } => {
            assert_eq!(method.as_deref(), Some("PUT"));
            assert_eq!(path.as_deref(), Some("/v1/orders?keep=yes&page=2"));
            let hdrs = headers.unwrap();
            assert!(!hdrs.iter().any(|(k, _)| k.eq_ignore_ascii_case("x-drop")));
            assert!(
                hdrs.iter()
                    .any(|(k, v)| k == "x-token" && v == "vicanso-secret")
            );
            assert!(
                hdrs.iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("content-type")
                        && v == "application/json; charset=utf-8")
            );
            let body_json: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
            assert_eq!(body_json["item"], "book");
            assert_eq!(body_json["env"], "staging");
            assert_eq!(comment.as_deref(), Some("mutated-req"));
        }
        other => panic!("expected Mutate, got {other:?}"),
    }

    // 2. respondWith short-circuit
    let sc = eval_request_script_async(
        hub.hook_session_host(),
        rewrite,
        ScriptRequestInput {
            flow_id: 11,
            method: "GET".into(),
            scheme: "https".into(),
            host: "api.vicanso.dev".into(),
            url: "https://api.vicanso.dev/v1/mock".into(),
            path: "/v1/mock".into(),
            headers: vec![("Authorization".into(), "Bearer tok-9".into())],
            body: Vec::new(),
        },
    )
    .await
    .expect("short-circuit request");
    match sc {
        ScriptRequestOutcome::RespondWith {
            status,
            headers,
            body,
            comment,
        } => {
            assert_eq!(status, 201);
            assert_eq!(body, b"ok=yes&token=Bearer+tok-9");
            assert!(headers.iter().any(|(k, v)| k == "X-Mock" && v == "true"));
            assert_eq!(comment.as_deref(), Some("short-circuited"));
        }
        other => panic!("expected RespondWith, got {other:?}"),
    }

    // 3. onResponse pure mutation
    let res_patch = resolve_script_by_id(&dir.path, &cfg, "res-patch").unwrap();
    let res_out = eval_response_script_async(
        hub.hook_session_host(),
        res_patch,
        ScriptResponseInput {
            flow_id: 12,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/orders".into(),
            url: "https://api.vicanso.dev/v1/orders".into(),
            status: 200,
            headers: vec![("Server".into(), "zniff-upstream".into())],
            body: br#"{"ok":true}"#.to_vec(),
        },
    )
    .await
    .expect("mutate response");
    assert_eq!(res_out.status, Some(202));
    assert_eq!(res_out.comment.as_deref(), Some("mutated-res"));
    let out_hdrs = res_out.headers.unwrap();
    assert!(
        out_hdrs
            .iter()
            .any(|(k, v)| k == "X-Upstream" && v == "zniff-upstream")
    );
    let out_body: serde_json::Value = serde_json::from_slice(&res_out.body.unwrap()).unwrap();
    assert_eq!(out_body["ok"], true);
    assert_eq!(out_body["wrapped"], true);

    // 4. Live Interceptor enforces 16-read quota on zniff.flows.*
    let seeded = record_sample_flow(
        &hub,
        "api.vicanso.dev",
        "/v1/seed",
        "tok-seed",
        br#"{"q":1}"#,
        br#"{"a":1}"#,
    );
    dir.write_script(
        "quota.tsx",
        r#"
export const meta = { match: "api.vicanso.dev" };
export function onRequest(ctx) {
  for (let i = 0; i < 17; i++) {
    zniff.flows.requestBody(ctx.id);
  }
  return {};
}
"#,
    );
    let quota_script = resolve_script_by_id(&dir.path, &[], "quota").unwrap();
    let quota_err = eval_request_script_async(
        hub.hook_session_host(),
        quota_script,
        ScriptRequestInput {
            flow_id: seeded,
            method: "GET".into(),
            scheme: "https".into(),
            host: "api.vicanso.dev".into(),
            url: "https://api.vicanso.dev/v1/seed".into(),
            path: "/v1/seed".into(),
            headers: vec![],
            body: Vec::new(),
        },
    )
    .await
    .unwrap_err();
    assert!(quota_err.contains("quota exceeded"), "{quota_err}");
}

#[tokio::test]
async fn action_script_returns_summary_and_view_with_flows_and_circuit_breaker() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempScriptsDir::new("action");
    let hub = open_test_hub(&dir.path);

    let flow_small = record_sample_flow(
        &hub,
        "api.vicanso.dev",
        "/v1/small",
        "tok-small",
        br#"{"ping":1}"#,
        br#"{"pong":1}"#,
    );
    // >16 KiB spills to zniff-spill/ on mark_finished!
    let spilled_req = vec![b'A'; 20 * 1024];
    let spilled_res = vec![b'B'; 20 * 1024];
    let flow_spilled = record_sample_flow(
        &hub,
        "api.vicanso.dev",
        "/v1/spilled",
        "tok-spilled",
        &spilled_req,
        &spilled_res,
    );

    dir.write_script(
        "audit.tsx",
        r#"
import type { ActionContext, ActionResult, ScriptMeta } from "zniff/script";
import { Section, Badge, KeyValue } from "zniff/script";

export const meta: ScriptMeta = {
  name: "Audit Flows",
  timeoutMs: 1500,
};

export function onAction(ctx: ActionContext): ActionResult {
  const ids = zniff.flows.ids(ctx.filter);
  let totalResBytes = 0;
  for (const id of ids) {
    const body = zniff.flows.responseBody(id);
    totalResBytes += body ? body.byteLength : 0;
    if (id === ctx.selectedId) {
      zniff.flows.setComment(id, "action-audited");
      zniff.flows.setPinned(id, true);
    }
  }
  const digest = zniff.crypto.sha256Hex(zniff.codec.utf8Encode(ctx.vars.tag ?? "default"));
  return {
    summary: `audited=${ids.length}:bytes=${totalResBytes}:sel=${ctx.selectedId}`,
    view: (
      <Section title="Audit Report">
        <Badge tone="ok">{String(ids.length)}</Badge>
        <KeyValue label="Digest" value={digest.slice(0, 12)} />
      </Section>
    ),
  };
}
"#,
    );

    dir.write_script(
        "no-action.tsx",
        r#"export function inspect() { return {}; }"#,
    );

    let cfg = vec![ScriptConfig {
        id: "audit".into(),
        enabled: false, // Even if auto-interception disabled, manual onAction still executes.
        vars: BTreeMap::from([("tag".into(), "vicanso".into())]),
    }];

    let report = eval_action_script_async(
        &dir.path,
        &cfg,
        hub.hook_session_host(),
        "audit",
        "host:api.vicanso.dev",
        Some(flow_spilled),
    )
    .await
    .expect("onAction succeeds");
    assert_eq!(report.script_id, "audit");
    assert_eq!(
        report.summary,
        format!("audited=2:bytes=20490:sel={flow_spilled}")
    );
    assert_eq!(report.view.len(), 1);
    assert!(
        matches!(&report.view[0], PreviewCardNode::Section { title, .. } if title == "Audit Report")
    );

    hub.with_session(|s| {
        assert_eq!(s.get(flow_spilled).unwrap().comment, "action-audited");
        assert!(s.get(flow_spilled).unwrap().pinned);
        assert!(s.get(flow_small).unwrap().comment.is_empty());
    });

    // Confirm onAction ignores legacy `cards` and works synchronously on desktop worker thread.
    dir.write_script(
        "action-cards.tsx",
        r#"export function onAction() { return { summary: "only-summary", cards: <Badge tone="warn">LEGACY</Badge> }; }"#,
    );
    let no_cards_report = eval_action_script_async(
        &dir.path,
        &cfg,
        hub.hook_session_host(),
        "action-cards",
        "",
        None,
    )
    .await
    .expect("action-cards evaluates");
    assert_eq!(no_cards_report.summary, "only-summary");
    assert!(no_cards_report.view.is_empty());

    let blocking = eval_action_script_blocking(
        &dir.path,
        &cfg,
        hub.hook_session_host(),
        "action-cards",
        "",
        None,
    )
    .expect("blocking action");
    assert_eq!(blocking.summary, "only-summary");

    // Missing onAction export refuses cleanly before VM execution.
    let err = eval_action_script_async(
        &dir.path,
        &cfg,
        hub.hook_session_host(),
        "no-action",
        "",
        None,
    )
    .await
    .unwrap_err();
    assert!(err.contains("does not export `onAction`"));

    // 3 consecutive timeouts trip the circuit breaker; editing/resetting recovers.
    dir.write_script(
        "spin.tsx",
        r#"
export const meta = { match: "api.vicanso.dev", timeoutMs: 25 };
export function inspect() {
  while (true) {}
}
"#,
    );
    let spin = resolve_script_by_id(&dir.path, &[], "spin").unwrap();
    let empty_inspect = Arc::new(ScriptInspectInput {
        flow_id: 99,
        protocol: "HTTP/1.1".into(),
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/spin".into(),
        url: "https://api.vicanso.dev/spin".into(),
        status: Some(200),
        error: None,
        elapsed_ms: Some(1),
        req_headers: vec![],
        req_body: vec![],
        res_headers: vec![],
        res_body: vec![],
    });
    for attempt in 1..=3 {
        let err = eval_inspect_script_async(
            hub.hook_session_host(),
            spin.clone(),
            Arc::clone(&empty_inspect),
        )
        .await
        .unwrap_err();
        if attempt < 3 {
            assert!(err.contains("timed out"), "attempt {attempt}: {err}");
        } else {
            assert!(err.contains("circuit breaker tripped"), "attempt 3: {err}");
        }
    }
    let blocked =
        eval_inspect_script_async(hub.hook_session_host(), spin, Arc::clone(&empty_inspect))
            .await
            .unwrap_err();
    assert!(blocked.contains("circuit breaker tripped"));

    let key = crate::script_store::script_circuit_key(&scripts_dir(&dir.path).join("spin.tsx"));
    assert!(crate::script_worker::is_circuit_tripped(&key));
    reset_script_circuit_for_file(&dir.path, "spin.tsx").unwrap();
    assert!(!crate::script_worker::is_circuit_tripped(&key));
}
