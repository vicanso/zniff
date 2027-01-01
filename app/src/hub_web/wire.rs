use super::*;

pub(super) fn parse_paused(value: &Value) -> Option<(u64, BreakSide)> {
    let id = value.get("id").and_then(Value::as_u64)?;
    let side = match value.get("side").and_then(Value::as_str).unwrap_or("") {
        "response" => BreakSide::Response,
        _ => BreakSide::Request,
    };
    Some((id, side))
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct ApiFlowsPayload {
    pub total: Option<u64>,
    pub total_matching: Option<u64>,
    pub session_total: Option<u64>,
    pub session_epoch: Option<u64>,
    pub omitted: Option<u64>,
    pub has_more_older: Option<bool>,
    pub oldest_id: Option<u64>,
    pub flows: Option<Vec<ApiFlowView>>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ApiConnInfo {
    dns_ms: Option<u64>,
    tcp_ms: Option<u64>,
    tls_ms: Option<u64>,
    reused: Option<bool>,
    server_addr: Option<String>,
    tls_version: Option<String>,
    client_cert: Option<String>,
    dialed_before_start: Option<bool>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct ApiRuleHit {
    group: Option<String>,
    line: Option<u64>,
    verb: Option<String>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct ApiFlowView {
    id: Option<u64>,
    rev: Option<u64>,
    protocol: Option<String>,
    method: Option<String>,
    host: Option<String>,
    path: Option<String>,
    url: Option<String>,
    client_ip: Option<String>,
    conn_info: Option<ApiConnInfo>,
    status: Option<u16>,
    grpc_status: Option<i32>,
    is_grpc: Option<bool>,
    error: Option<String>,
    started_ms: Option<u64>,
    response_ms: Option<u64>,
    finished_ms: Option<u64>,
    request_bytes: Option<u64>,
    response_bytes: Option<u64>,
    pinned: Option<bool>,
    color: Option<String>,
    rule_hit: Option<String>,
    rule_hits: Option<Vec<ApiRuleHit>>,
    comment: Option<String>,
    relay_source: Option<String>,
}

pub(super) fn view_from_api(item: ApiFlowView) -> Option<CachedFlowView> {
    let conn = item.conn_info.unwrap_or_default();
    let rule_hits = item
        .rule_hits
        .unwrap_or_default()
        .into_iter()
        .take(crate::session::MAX_RULE_HITS)
        .filter_map(|hit| {
            let verb = hit.verb?;
            if verb.is_empty() {
                return None;
            }
            let group_name = hit.group.filter(|s| !s.is_empty());
            let line_no = hit.line.unwrap_or(0) as usize;
            Some(crate::session::RuleHit {
                group_name,
                line_no,
                verb,
            })
        })
        .collect();
    Some(CachedFlowView {
        id: item.id?,
        rev: item.rev.unwrap_or(0),
        protocol: Protocol::from_label(item.protocol.as_deref().unwrap_or("")),
        method: item.method.unwrap_or_default(),
        host: item.host.unwrap_or_default(),
        path: item.path.unwrap_or_default(),
        url: item.url.unwrap_or_default(),
        client_ip: item.client_ip.unwrap_or_default(),
        conn_info: ConnInfo {
            dns_ms: conn.dns_ms,
            tcp_ms: conn.tcp_ms,
            tls_ms: conn.tls_ms,
            reused: conn.reused.unwrap_or(false),
            server_addr: conn.server_addr.unwrap_or_default(),
            tls_version: conn.tls_version.unwrap_or_default(),
            client_cert: conn.client_cert.unwrap_or_default(),
            dialed_before_start: conn.dialed_before_start.unwrap_or(false),
        },
        status: item.status,
        error: item.error,
        started: millis_time(item.started_ms.unwrap_or(0)),
        response_at: item.response_ms.map(millis_time),
        finished_at: item.finished_ms.map(millis_time),
        request_bytes: item.request_bytes.unwrap_or(0),
        response_bytes: item.response_bytes.unwrap_or(0),
        pinned: item.pinned.unwrap_or(false),
        color: item.color.filter(|s| !s.trim().is_empty()),
        rule_hit: item.rule_hit.unwrap_or_default(),
        rule_hits,
        comment: item.comment.unwrap_or_default(),
        relay_source: item.relay_source.filter(|text| !text.is_empty()),
        grpc_status: item.grpc_status,
        is_grpc: item.is_grpc.unwrap_or(false),
    })
}

fn body_field(value: &Value, text_key: &str, b64_key: &str) -> Vec<u8> {
    if let Some(b64) = value.get(b64_key).and_then(Value::as_str)
        && let Some(bytes) = crate::session::base64_decode(b64)
    {
        return bytes;
    }
    text_field(value, text_key).into_bytes()
}

pub(super) fn parse_detail(value: &Value) -> Option<CachedFlowDetail> {
    Some(CachedFlowDetail {
        id: value.get("id").and_then(Value::as_u64)?,
        rev: value.get("rev").and_then(Value::as_u64).unwrap_or(0),
        request_headers: pairs(value.get("request_headers")),
        response_headers: pairs(value.get("response_headers")),
        response_trailers: pairs(value.get("response_trailers")),
        request_body: body_field(value, "request_body", "request_body_b64"),
        response_body: body_field(value, "response_body", "response_body_b64"),
        request_truncated: value
            .get("request_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        response_truncated: value
            .get("response_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        request_encoding_error: value
            .get("request_encoding_error")
            .and_then(Value::as_str)
            .map(str::to_string),
        response_encoding_error: value
            .get("response_encoding_error")
            .and_then(Value::as_str)
            .map(str::to_string),
        request_expired: value
            .get("request_expired")
            .and_then(Value::as_u64)
            .map(|len| len as usize),
        response_expired: value
            .get("response_expired")
            .and_then(Value::as_u64)
            .map(|len| len as usize),
        messages: value
            .get("messages")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(parse_message).collect())
            .unwrap_or_default(),
        messages_truncated: value
            .get("messages_truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_message(value: &Value) -> Option<Message> {
    let direction = match value.get("direction").and_then(Value::as_str).unwrap_or("") {
        "response" => Direction::Response,
        _ => Direction::Request,
    };
    Some(Message {
        direction,
        kind: text_field(value, "kind"),
        text: text_field(value, "text"),
    })
}

fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let pair = item.as_array()?;
                    Some((
                        pair.first()
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        pair.get(1)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn text_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn millis_time(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(millis)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct WebLayoutEntry {
    pub id: String,
    pub label: String,
    pub file_name: String,
    pub source: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct WebLayoutsPayload {
    pub layouts: Vec<WebLayoutEntry>,
    pub default_template: String,
}
