//! HAR 1.2 zniff metadata extension helpers (`_zniff*`, `_responseTrailers`, `_zniffConnInfo`).

use serde_json::{Map, Value, json};

use crate::session::{ConnInfo, Flow, MAX_RULE_HITS, RuleHit};

pub(super) fn append_common_metadata(obj: &mut Value, flow: &Flow, include_comment: bool) {
    if flow.pinned {
        obj["_zniffPinned"] = json!(true);
    }
    if include_comment && !flow.comment.is_empty() {
        obj["comment"] = json!(flow.comment);
    }
    if !flow.comment.is_empty() {
        obj["_zniffComment"] = json!(flow.comment);
    }
    if let Some(color) = flow.color() {
        obj["_zniffColor"] = json!(color);
    }
}

pub(super) fn append_conn_info(obj: &mut Value, conn_info: &ConnInfo) {
    if !conn_info.server_addr.is_empty() {
        let ip_only = conn_info
            .server_addr
            .parse::<std::net::SocketAddr>()
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|_| conn_info.server_addr.clone());
        obj["serverIPAddress"] = json!(ip_only);
        obj["_serverAddress"] = json!(conn_info.server_addr);
    }
    if !conn_info.tls_version.is_empty() {
        obj["_tlsVersion"] = json!(conn_info.tls_version);
    }
    if !conn_info.client_cert.is_empty() {
        obj["_clientCert"] = json!(conn_info.client_cert);
    }
    if conn_info.reused {
        obj["_reusedConnection"] = json!(true);
    }
    if conn_info.dialed_before_start {
        obj["_dialedBeforeStart"] = json!(true);
    }
    if !conn_info.is_empty() || conn_info.dialed_before_start {
        let mut info = Map::new();
        if let Some(dns_ms) = conn_info.dns_ms {
            info.insert("dnsMs".into(), json!(dns_ms));
        }
        if let Some(tcp_ms) = conn_info.tcp_ms {
            info.insert("tcpMs".into(), json!(tcp_ms));
        }
        if let Some(tls_ms) = conn_info.tls_ms {
            info.insert("tlsMs".into(), json!(tls_ms));
        }
        if conn_info.reused {
            info.insert("reused".into(), json!(true));
        }
        if !conn_info.server_addr.is_empty() {
            info.insert("serverAddr".into(), json!(conn_info.server_addr));
        }
        if !conn_info.tls_version.is_empty() {
            info.insert("tlsVersion".into(), json!(conn_info.tls_version));
        }
        if !conn_info.client_cert.is_empty() {
            info.insert("clientCert".into(), json!(conn_info.client_cert));
        }
        info.insert(
            "dialedBeforeStart".into(),
            json!(conn_info.dialed_before_start),
        );
        obj["_zniffConnInfo"] = Value::Object(info);
    }
}

pub(super) fn append_rule_hits(obj: &mut Value, flow: &Flow) {
    if !flow.rule_hits.is_empty() {
        obj["_zniffRules"] = Value::Array(
            flow.rule_hits
                .iter()
                .map(|hit| {
                    json!({
                        "group": hit.group_name,
                        "line": hit.line_no,
                        "verb": hit.verb,
                    })
                })
                .collect(),
        );
    } else if !flow.rule_hit.is_empty() {
        obj["_zniffRules"] = Value::Array(
            flow.rule_hit
                .split_whitespace()
                .map(|verb| json!({ "group": Value::Null, "line": 0, "verb": verb }))
                .collect(),
        );
    }
}

pub(super) fn import_conn_info(
    entry: &Value,
    timings: Option<&Value>,
    non_negative_ms: fn(Option<&Value>) -> Option<u64>,
) -> ConnInfo {
    let ci = entry.get("_zniffConnInfo").and_then(Value::as_object);
    let dns_ms = ci
        .and_then(|o| non_negative_ms(o.get("dnsMs")))
        .or_else(|| non_negative_ms(timings.and_then(|t| t.get("dns"))));
    let tcp_ms = ci
        .and_then(|o| non_negative_ms(o.get("tcpMs")))
        .or_else(|| non_negative_ms(timings.and_then(|t| t.get("connect"))));
    let tls_ms = ci
        .and_then(|o| non_negative_ms(o.get("tlsMs")))
        .or_else(|| non_negative_ms(timings.and_then(|t| t.get("ssl"))));
    let server_addr = ci
        .and_then(|o| o.get("serverAddr"))
        .or_else(|| entry.get("_serverAddress"))
        .or_else(|| entry.get("serverIPAddress"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let tls_version = ci
        .and_then(|o| o.get("tlsVersion"))
        .or_else(|| entry.get("_tlsVersion"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let client_cert = ci
        .and_then(|o| o.get("clientCert"))
        .or_else(|| entry.get("_clientCert"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default()
        .to_string();
    let reused = ci
        .and_then(|o| o.get("reused"))
        .and_then(Value::as_bool)
        .or_else(|| entry.get("_reusedConnection").and_then(Value::as_bool))
        .unwrap_or(false);
    let dialed_before_start = ci
        .and_then(|o| o.get("dialedBeforeStart"))
        .and_then(Value::as_bool)
        .or_else(|| entry.get("_dialedBeforeStart").and_then(Value::as_bool))
        .unwrap_or_else(|| ci.is_none() && entry.get("_serverAddress").is_none());
    ConnInfo {
        dns_ms,
        tcp_ms,
        tls_ms,
        reused,
        server_addr,
        tls_version,
        client_cert,
        dialed_before_start,
    }
}

pub(super) fn import_rule_hits(entry: &Value) -> Vec<RuleHit> {
    let Some(arr) = entry.get("_zniffRules").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let verb = item
                .get("verb")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let group_name = item
                .get("group")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let line_no = item
                .get("line")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(0);
            Some(RuleHit {
                group_name,
                line_no,
                verb,
            })
        })
        .take(MAX_RULE_HITS)
        .collect()
}

pub(super) fn trimmed_non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
