//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server and stdio bridge.
//!
//! Exposes captured flows, details, rule inspection/modification, and request
//! replay over loopback (`http://127.0.0.1:<port>/mcp`) and `zniff --mcp` stdio.

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::present;
use crate::proxy::{BreakDecision, BreakSide, Hub, ReplayOverride, replay_once};
use crate::rules;
use crate::session::{FilteredStats, SessionFacets};

#[path = "mcp_handlers.rs"]
mod handlers;

use handlers::{
    tool_annotate_flow, tool_clear_flows, tool_generate_openapi, tool_get_flow_detail,
    tool_get_rules, tool_get_session_summary, tool_list_flows, tool_manage_breaks,
    tool_replay_flow, tool_set_rules,
};

const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

fn mcp_lang() -> crate::i18n::Lang {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return crate::i18n::lang_from_tag(trimmed);
            }
        }
    }
    crate::i18n::Lang::En
}

fn mcp_localize_error(err: &str) -> String {
    crate::i18n::localize_error(mcp_lang(), err)
}

pub fn mcp_config_json(port: u16) -> String {
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "zniff": {
                "url": format!("http://127.0.0.1:{port}/mcp")
            }
        }
    }))
    .unwrap_or_default()
}

fn core_read_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "list_flows",
            "description": "List captured HTTP(S)/WebSocket/gRPC flows in zniff (newest first). Filter tokens are AND-combined (`|` or `,` for OR within a token): `host:`/`domain:` (`*.` wildcard), `path:`, method (`GET`, `POST`, ...), status (`200`, `4xx`, `5xx`, `失败`/`err`), `grpc:` (`0`, `ok`, `err`, `NOT_FOUND`, ...), `type:`/`ct:`, `body:` (req/res/WS), `header:` (keyword, `name=val`, or `name:val`), `note:`/`comment:`, `color:` (`red`/`orange`/`yellow`/`green`/`blue`/`purple`/`any`, or Chinese color names), `repeat:`/`repeat:<id>`, `op:`/`gql:`/`operation:` (`*` wildcard), `ip:`/`client:`/`app:`/`proc:`, `pin:`, `slow:` (>=1s), `mute:`/`-term` (exclude), or bare words matching host/path/comment.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "description": "Optional zniff filter expression (AND terms; use `|` or `,` inside a term for OR, e.g. `host:api.example.com|cdn.example.com 5xx -path:/health`)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of flows to return (1..=200, default 50)."
                    }
                }
            }
        }),
        json!({
            "name": "get_flow_detail",
            "description": "Get full details of a captured flow by id, including request/response headers, decoded bodies (with Protobuf/gRPC/MessagePack preview and spill expiration info), GraphQL operation label, connection metadata, timing breakdown (DNS/TCP/TLS/Wait/Download), and WebSocket/SSE messages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "integer",
                        "description": "Flow ID from list_flows."
                    }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "get_session_summary",
            "description": "Get aggregate traffic statistics (counts by status class, total bytes, average latency, slowest flow) and domain/client-app facets for the session or a filter expression.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "description": "Optional zniff filter expression to scope statistics and facets."
                    }
                }
            }
        }),
        json!({
            "name": "annotate_flow",
            "description": "Set or clear a flow's note/comment, highlight color tag, and/or pinned (starred, up to 32 flows) state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "integer",
                        "description": "Flow ID to annotate."
                    },
                    "comment": {
                        "type": "string",
                        "description": "Optional note text for the flow (pass empty string to clear)."
                    },
                    "pinned": {
                        "type": "boolean",
                        "description": "Optional pin/star state (`true` to pin and keep inline in memory, `false` to unpin)."
                    },
                    "color": {
                        "type": "string",
                        "description": "Optional highlight color tag (`red`, `orange`, `yellow`, `green`, `blue`, `purple`, Chinese color names, or empty string / `clear` to remove)."
                    }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "get_rules",
            "description": "Get the active zniff rewrite/breakpoint/mock rules text, TLS bypass list, and rule switch states.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
    ]
}

fn core_write_rule_and_replay_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "replay_flow",
            "description": "Replay an existing captured flow by id (or send a composed HTTP/HTTPS request when url is provided), optionally overriding method, url, headers, or body.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "integer",
                        "description": "Optional source flow ID to replay."
                    },
                    "method": {
                        "type": "string",
                        "description": "Optional HTTP method override (e.g. GET, POST)."
                    },
                    "url": {
                        "type": "string",
                        "description": "Optional target URL override (required when id is omitted)."
                    },
                    "headers": {
                        "type": "string",
                        "description": "Optional raw request headers (`Name: Value` per line) to override."
                    },
                    "body": {
                        "type": "string",
                        "description": "Optional request body string override."
                    }
                }
            }
        }),
        json!({
            "name": "set_rules",
            "description": "Set or append zniff rules and/or toggle `rules_enabled` / `breaks_enabled`. Validates syntax before applying. `<pat>` is `<host>[/<path>]` (`*` matches all, `*.example.com/v1`, `*/api`). Templates (one per line):\n- `replace <pat> req|res <from> -> [to] [op=<gql>]`\n- `map-remote <pat> <http(s)://target> [op=<gql>]`\n- `map-local <pat> [file_or_dir] [status=<code>] [delay=<ms|s>] [fallback] [op=<gql>]`\n- `delay <pat> <ms|s> [op=<gql>]`\n- `break <pat> [op=<gql>]` / `break-res <pat> [op=<gql>]`\n- `header <pat> req|res set <Name> <Value> [op=<gql>]` | `header <pat> req|res del <Name> [op=<gql>]`\n- `query <pat> set <Key> <Value> [op=<gql>]` | `query <pat> del <Key> [op=<gql>]`\n- `json <pat> req|res set <ptr_or_path> <json_val> [op=<gql>]` | `json <pat> req|res del <ptr_or_path> [op=<gql>]`\n- `cors <pat>`\n- `no-cache <pat> [op=<gql>]`\n- `block <pat> [status=<code,default 403>|drop|reset] [op=<gql>]`\n- `throttle <pat> <2g|3g|4g|rate>` | `throttle <pat> [down=<rate>] [up=<rate>]`\n- `cert <host> <cert.pem> [key.pem]`\n- `client-cert <host> <cert.pem> [key.pem]`\n- `resolve <host> <ip_or_host>[:<port>]` (aliases `dns`, `hosts`)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rules": {
                        "type": "string",
                        "description": "Optional rules DSL text (one rule per line; `#` starts a comment). Omit to toggle switches without changing rules."
                    },
                    "append": {
                        "type": "boolean",
                        "description": "When true, appends `rules` to existing rules instead of replacing them."
                    },
                    "rule_groups": {
                        "type": "array",
                        "description": "Optional list of named toggleable rule groups (`[{name, enabled, rules}]`). Evaluated alongside workspace `rules` when enabled.",
                        "items": {
                            "type": "object",
                            "required": ["name"],
                            "properties": {
                                "name": { "type": "string" },
                                "enabled": { "type": "boolean" },
                                "rules": { "type": "string" }
                            }
                        }
                    },
                    "rules_enabled": {
                        "type": "boolean",
                        "description": "Optional switch to enable or disable rule evaluation."
                    },
                    "breaks_enabled": {
                        "type": "boolean",
                        "description": "Optional switch to enable or disable `break` / `break-res` interception."
                    }
                }
            }
        }),
    ]
}

fn core_write_control_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "clear_flows",
            "description": "Clear captured flows from the current zniff session (all flows or only unpinned flows).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "keep_pinned": {
                        "type": "boolean",
                        "description": "When true, keeps pinned/starred flows and clears only unpinned flows (default false)."
                    }
                }
            }
        }),
        json!({
            "name": "manage_breaks",
            "description": "Inspect and control requests/responses currently paused at `break` / `break-res` breakpoints.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["list", "continue", "continue_all", "drop"],
                        "description": "Breakpoint queue operation to execute."
                    },
                    "id": {
                        "type": "integer",
                        "description": "Optional paused flow id to promote to the queue head before `continue` or `drop`."
                    },
                    "status": {
                        "type": "integer",
                        "description": "Optional HTTP status code (100-599) override when continuing a response breakpoint."
                    },
                    "headers": {
                        "type": ["string", "object"],
                        "description": "Optional replacement headers (`Name: Value` lines or JSON object) when continuing."
                    },
                    "body": {
                        "type": "string",
                        "description": "Optional UTF-8 replacement body when continuing."
                    }
                }
            }
        }),
        json!({
            "name": "generate_openapi",
            "description": "Synthesize an OpenAPI 3.0.3 JSON specification from captured HTTP(S) flows matching an optional zniff filter.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "description": "Optional zniff filter expression (e.g. `host:api.vicanso.dev status:2xx`). Empty includes all flows."
                    },
                    "redact": {
                        "type": "boolean",
                        "description": "When true (default false), redacts sensitive headers/tokens/fields using saved redaction settings before synthesis."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["json", "yaml"],
                        "description": "Optional output format (`json` default, or `yaml` to include a YAML string in the response)."
                    }
                }
            }
        }),
    ]
}

pub fn tools_list_value() -> Value {
    let mut tools = core_read_tool_schemas();
    // Preserve exact order expected by callers/tests:
    // list_flows, get_flow_detail, get_session_summary, annotate_flow, replay_flow,
    // get_rules, set_rules, clear_flows, manage_breaks, generate_openapi
    let get_rules = tools.pop().expect("get_rules");
    let mut write_tools = core_write_rule_and_replay_tool_schemas();
    let replay_flow = write_tools.remove(0);
    tools.push(replay_flow);
    tools.push(get_rules);
    tools.extend(write_tools);
    tools.extend(core_write_control_tool_schemas());
    tools.extend(crate::mcp_tools::extra_tool_schemas());
    json!({ "tools": tools })
}

pub async fn handle_http_jsonrpc(hub: Arc<Hub>, body: &[u8]) -> Option<Vec<u8>> {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(err) => {
            let resp = jsonrpc_error(Value::Null, -32700, format!("Parse error: {err}"));
            return serde_json::to_vec(&resp).ok();
        }
    };
    if let Some(batch) = parsed.as_array() {
        let mut out = Vec::new();
        for item in batch {
            if let Some(res) = handle_single_request(Arc::clone(&hub), item).await {
                out.push(res);
            }
        }
        if out.is_empty() {
            None
        } else {
            serde_json::to_vec(&Value::Array(out)).ok()
        }
    } else {
        let res = handle_single_request(hub, &parsed).await?;
        serde_json::to_vec(&res).ok()
    }
}

async fn handle_single_request(hub: Arc<Hub>, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications have no `id` and expect no response object.
    let id = id?;

    if let Some(static_res) = handle_discovery_method(&id, method, &params) {
        return Some(static_res);
    }

    match method {
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let tool_res = call_tool(hub, name, &args).await;
            Some(jsonrpc_ok(id, tool_res))
        }
        "resources/read" => match crate::mcp_resources::handle_resources_read(&hub, &params) {
            Ok(res) => Some(jsonrpc_ok(id, res)),
            Err((code, msg)) => Some(jsonrpc_error(id, code, msg)),
        },
        "prompts/get" => match crate::mcp_resources::handle_prompts_get(&hub, &params) {
            Ok(res) => Some(jsonrpc_ok(id, res)),
            Err((code, msg)) => Some(jsonrpc_error(id, code, msg)),
        },
        _ => Some(jsonrpc_error(
            id,
            -32601,
            format!("Method not found: {method}"),
        )),
    }
}

fn handle_discovery_method(id: &Value, method: &str, params: &Value) -> Option<Value> {
    match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let version = match requested {
                "2025-03-26" | "2024-11-05" => requested,
                _ => DEFAULT_PROTOCOL_VERSION,
            };
            Some(jsonrpc_ok(
                id.clone(),
                json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": {},
                        "resources": {},
                        "prompts": {}
                    },
                    "serverInfo": {
                        "name": "zniff",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            ))
        }
        "ping" => Some(jsonrpc_ok(id.clone(), json!({}))),
        "tools/list" => Some(jsonrpc_ok(id.clone(), tools_list_value())),
        "resources/list" => Some(jsonrpc_ok(
            id.clone(),
            crate::mcp_resources::resources_list_value(),
        )),
        "prompts/list" => Some(jsonrpc_ok(
            id.clone(),
            crate::mcp_resources::prompts_list_value(),
        )),
        _ => None,
    }
}

async fn call_tool(hub: Arc<Hub>, name: &str, args: &Value) -> Value {
    match name {
        "list_flows" => tool_list_flows(&hub, args),
        "get_flow_detail" => tool_get_flow_detail(&hub, args),
        "get_session_summary" => tool_get_session_summary(&hub, args),
        "annotate_flow" => tool_annotate_flow(&hub, args),
        "replay_flow" => tool_replay_flow(hub, args).await,
        "get_rules" => tool_get_rules(&hub),
        "set_rules" => tool_set_rules(&hub, args),
        "clear_flows" => tool_clear_flows(&hub, args),
        "manage_breaks" => tool_manage_breaks(&hub, args),
        "generate_openapi" => tool_generate_openapi(&hub, args),
        "wait_for_flow" => crate::mcp_tools::tool_wait_for_flow(hub, args).await,
        "mock_flow" | "add_rule_from_flow" => crate::mcp_tools::tool_mock_flow(&hub, args),
        "diff_flows" => crate::mcp_tools::tool_diff_flows(&hub, args),
        "list_scripts" => crate::mcp_tools::tool_list_scripts(&hub),
        "run_script" => crate::mcp_tools::tool_run_script(hub, args).await,
        "send_ws_frame" => crate::mcp_tools::tool_send_ws_frame(&hub, args),
        _ => tool_error(format!("Unknown tool: {name}")),
    }
}

pub(crate) fn may_have_graphql_request_body(f: &crate::session::Flow) -> bool {
    if matches!(
        f.method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS" | "CONNECT" | "TRACE"
    ) {
        return false;
    }
    match present::content_type(&f.request_headers) {
        Some(ct) => {
            let lower = ct.to_ascii_lowercase();
            lower.contains("json") || lower.contains("graphql") || lower.starts_with("text/plain")
        }
        None => true,
    }
}

pub(crate) fn flow_summary_json(f: &crate::session::Flow) -> Value {
    let tb = present::flow_timing_breakdown(f);
    let graphql_op = present::graphql_operation_label(&f.path, &f.request_body);
    let grpc_status = zniff_core::grpc::grpc_status(f);
    let grpc_status_name = grpc_status.and_then(zniff_core::grpc::grpc_status_name);
    let grpc_message = zniff_core::grpc::grpc_message(f);
    json!({
        "id": f.id,
        "method": f.method,
        "url": f.url,
        "host": f.host,
        "path": f.path,
        "protocol": f.protocol.label(),
        "status": f.status,
        "grpc_status": grpc_status,
        "grpc_status_name": grpc_status_name,
        "grpc_message": grpc_message,
        "error": f.error.as_deref().map(mcp_localize_error),
        "client_ip": f.client_ip,
        "elapsed_ms": f.elapsed_ms(),
        "request_bytes": f.req_bytes(),
        "response_bytes": f.res_bytes(),
        "graphql_op": graphql_op,
        "rule_hit": f.rule_hit,
        "comment": f.comment,
        "pinned": f.pinned,
        "color": f.color(),
        "timing": {
            "dns_ms": tb.dns_ms,
            "tcp_ms": tb.tcp_ms,
            "tls_ms": tb.tls_ms,
            "wait_ms": tb.wait_ms,
            "download_ms": tb.download_ms,
            "reused": tb.reused,
            "server_addr": tb.server_addr,
            "tls_version": tb.tls_version,
            "client_cert": if tb.client_cert.is_empty() { Value::Null } else { Value::String(tb.client_cert) },
        }
    })
}

pub(crate) fn summarize_flows_window_in_session(
    session: &crate::session::Session,
    ids_newest_first: &[u64],
) -> Vec<(Value, Option<(String, crate::session::BodyReadPlan)>)> {
    ids_newest_first
        .iter()
        .filter_map(|&id| {
            let f = session.get(id)?;
            let summary = flow_summary_json(f);
            let req_plan = (f.request_body.is_empty()
                && f.request_spill.is_some()
                && may_have_graphql_request_body(f))
            .then(|| {
                session
                    .plan_body_read(id, crate::session::Direction::Request)
                    .map(|plan| (f.path.clone(), plan))
            })
            .flatten();
            Some((summary, req_plan))
        })
        .collect()
}

pub(crate) fn finish_flow_summaries_outside_lock(
    items: Vec<(Value, Option<(String, crate::session::BodyReadPlan)>)>,
) -> Vec<Value> {
    items
        .into_iter()
        .map(|(mut summary, req_plan)| {
            if let Some((path, plan)) = req_plan {
                let bytes = plan.finish();
                if let Some(op) = present::graphql_operation_label(&path, &bytes)
                    && let Some(obj) = summary.as_object_mut()
                {
                    obj.insert("graphql_op".to_string(), json!(op));
                }
            }
            summary
        })
        .collect()
}

pub(crate) fn summarize_flows_window(hub: &Hub, ids_newest_first: &[u64]) -> Vec<Value> {
    let planned =
        hub.with_session(|session| summarize_flows_window_in_session(session, ids_newest_first));
    finish_flow_summaries_outside_lock(planned)
}

pub(crate) fn parse_headers_arg(val: &Value) -> Option<Vec<(String, String)>> {
    if let Some(text) = val.as_str() {
        let pairs = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() {
                    return None;
                }
                let (k, v) = line.split_once(':')?;
                Some((k.trim().to_string(), v.trim().to_string()))
            })
            .collect();
        return Some(pairs);
    }
    if let Some(obj) = val.as_object() {
        let pairs = obj
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect();
        return Some(pairs);
    }
    None
}

pub(crate) fn tool_json(data: &Value) -> Value {
    let text = serde_json::to_string_pretty(data).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": false
    })
}

pub(crate) fn tool_error(msg: impl Into<String>) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": msg.into()
            }
        ],
        "isError": true
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn jsonrpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

/// Runs the `zniff --mcp [port]` stdio bridge.
pub fn run_stdio_bridge(port: u16) -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
            let err = jsonrpc_error(Value::Null, -32700, "Parse error".into());
            if let Ok(text) = serde_json::to_string(&err) {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            }
            continue;
        };
        // Notifications have no `id`
        let Some(id) = parsed.get("id").cloned() else {
            continue;
        };
        let method = parsed.get("method").and_then(Value::as_str).unwrap_or("");
        let params = parsed.get("params").cloned().unwrap_or_else(|| json!({}));
        if let Some(local) = handle_discovery_method(&id, method, &params) {
            if let Ok(text) = serde_json::to_string(&local) {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            }
            continue;
        }
        let reply = match post_local_mcp(port, trimmed.as_bytes()) {
            Ok(Some(bytes)) => String::from_utf8(bytes).ok(),
            Ok(None) => None,
            Err(err) => {
                let fallback = jsonrpc_ok(
                    id,
                    tool_error(format!(
                        "Cannot connect to zniff local proxy on 127.0.0.1:{port} ({err}). Make sure zniff is open and capture is started."
                    )),
                );
                serde_json::to_string(&fallback).ok()
            }
        };
        if let Some(text) = reply {
            let _ = writeln!(stdout, "{}", text.trim());
            let _ = stdout.flush();
        }
    }
    0
}

fn post_local_mcp(port: u16, body: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(40)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(req.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&raw[..pos]);
    if head.starts_with("HTTP/1.1 202") || head.starts_with("HTTP/1.0 202") {
        return Ok(None);
    }
    let resp_body = raw[pos + 4..].to_vec();
    if resp_body.is_empty() {
        Ok(None)
    } else {
        Ok(Some(resp_body))
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
