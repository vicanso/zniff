use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};

use super::http::{json_reply, query_value_opt};
use super::{CachedLanInfo, LAN_CACHE_TTL, LIST_CAP, PREVIEW_CAP, Reply, Slot, WebPrefs};
use crate::proxy::{BreakSide, Hub, HubDesktopExt};
use crate::session::{self, Direction, Flow};

#[derive(Serialize)]
pub(super) struct StateRuntime {
    pub(super) capturing: bool,
    pub(super) listen: String,
    pub(super) listen_port: u16,
    pub(super) listen_all: bool,
    pub(super) flows: usize,
    pub(super) error: String,
    pub(super) share_id: String,
    pub(super) generation: u64,
    pub(super) session_rev: u64,
    pub(super) session_epoch: u64,
    pub(super) prefs_rev: u64,
    pub(super) paused: Option<PausedBody>,
    pub(super) paused_queue: Vec<PausedBody>,
    pub(super) active_ws_ids: Vec<u64>,
    pub(super) allow_denied_total: u64,
    pub(super) allow_denied_hosts: Vec<(String, u64)>,
    pub(super) lan_addrs: Vec<LanAddrBody>,
    pub(super) routed_v4: Option<String>,
    pub(super) paired_devices_count: usize,
    pub(super) paired_devices: Vec<crate::mobile_sync::PairedDevicePublic>,
}

#[derive(Clone, Serialize)]
pub(super) struct LanAddrBody {
    pub(super) name: String,
    pub(super) ip: String,
}

#[derive(Serialize)]
pub(super) struct StateBody {
    #[serde(flatten)]
    pub(super) runtime: StateRuntime,
    pub(super) commercial_enabled: bool,
    pub(super) license: crate::license::LicenseSummary,
    pub(super) prefs: PrefsBody,
}

#[derive(Serialize)]
pub(super) struct StateLiteBody {
    #[serde(flatten)]
    pub(super) runtime: StateRuntime,
    pub(super) prefs: PrefsLiteBody,
}

#[derive(Serialize)]
pub(super) struct PausedBody {
    pub(super) id: u64,
    pub(super) side: &'static str,
}

#[derive(Serialize)]
pub(super) struct PrefsBody {
    bypass: String,
    rules: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rule_groups: Vec<crate::config::RuleGroup>,
    scripts: Vec<crate::script_spec::ScriptConfig>,
    script_summaries: Vec<crate::script_spec::ScriptSummary>,
    upstream: String,
    proxy_auth: String,
    allow_hosts: String,
    allow_hosts_strict: bool,
    allow_hosts_locked: bool,
    ssl_keylog_path: String,
    ssl_keylog_locked: bool,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnels: bool,
    relay_accept: bool,
    relay_url: String,
    update_mirror_url: String,
    timeouts: crate::config::ProxyTimeouts,
    max_body_mb: u8,
    active_profile: String,
    filter: String,
    saved_profiles: Vec<crate::config::SavedProfile>,
    profile_history: Vec<crate::config::SavedProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    watch_rules: Vec<crate::config::WatchRule>,
    redact_export: bool,
    redact_strict: bool,
    redact_fields: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_error: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    config_path: String,
}

#[derive(Serialize)]
pub(super) struct PrefsLiteBody {
    proxy_auth: String,
    allow_hosts: String,
    allow_hosts_strict: bool,
    allow_hosts_locked: bool,
    ssl_keylog_path: String,
    ssl_keylog_locked: bool,
    rules_enabled: bool,
    breaks_enabled: bool,
    show_tunnels: bool,
    relay_accept: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_error: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    config_path: String,
}

pub(super) fn cached_lan_info(slot: &mut Slot) -> (Vec<LanAddrBody>, Option<String>) {
    let fresh = slot
        .lan_cache
        .as_ref()
        .is_some_and(|cached| cached.fetched_at.elapsed() < LAN_CACHE_TTL);
    if !fresh {
        let lan_addrs = crate::lan_addrs::lan_addrs()
            .into_iter()
            .map(|addr| LanAddrBody {
                name: addr.name,
                ip: addr.ip.to_string(),
            })
            .collect();
        let routed_v4 = crate::lan_addrs::routed_v4().map(|ip| ip.to_string());
        slot.lan_cache = Some(CachedLanInfo {
            fetched_at: Instant::now(),
            lan_addrs,
            routed_v4,
        });
    }
    let cached = slot.lan_cache.as_ref().expect("lan_cache populated");
    (cached.lan_addrs.clone(), cached.routed_v4.clone())
}

pub(super) fn state_runtime(slot: &mut Slot) -> StateRuntime {
    let listen = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.to_string())
        .unwrap_or_default();
    let listen_port = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.port())
        .unwrap_or(slot.capture_port);
    let (flows, session_rev, session_epoch) = slot
        .hub
        .with_session(|session| (session.len(), session.rev(), session.session_epoch()));
    let queue = slot.hub.paused_queue();
    let denied = slot.hub.allow_denied_summary();
    let paired_devices = slot.hub.mobile_sync().list_devices();
    let (lan_addrs, routed_v4) = cached_lan_info(slot);
    StateRuntime {
        capturing: slot.capture.is_some(),
        listen,
        listen_port,
        listen_all: slot.capture_ip.is_unspecified(),
        flows,
        error: slot.error.clone(),
        share_id: slot.hub.share_id().unwrap_or_default(),
        generation: slot.hub.generation(),
        session_rev,
        session_epoch,
        prefs_rev: slot.prefs_rev,
        paused: queue.first().map(|(id, side)| PausedBody {
            id: *id,
            side: break_side_name(*side),
        }),
        paused_queue: queue
            .iter()
            .map(|(id, side)| PausedBody {
                id: *id,
                side: break_side_name(*side),
            })
            .collect(),
        active_ws_ids: slot.hub.active_ws_ids(),
        allow_denied_total: denied.total,
        allow_denied_hosts: denied.hosts,
        lan_addrs,
        routed_v4,
        paired_devices_count: paired_devices.len(),
        paired_devices,
    }
}

fn config_status(slot: &Slot) -> (Option<String>, String) {
    let config_error = slot
        .prefs
        .config_dir
        .as_ref()
        .and_then(|dir| crate::config::last_load_error_for(dir, slot.prefs.dev_mode));
    let config_path = slot
        .prefs
        .config_dir
        .as_ref()
        .map(|dir| {
            crate::config::config_path_for(dir, slot.prefs.dev_mode)
                .display()
                .to_string()
        })
        .unwrap_or_default();
    (config_error, config_path)
}

pub(super) fn state_of(slot: &mut Slot) -> StateBody {
    let (config_error, config_path) = config_status(slot);
    let scripts = slot.hub.scripts();
    let scripts_dir_root = slot
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(|| slot.hub.ca.dir().to_path_buf());
    let script_summaries = crate::script_store::list_script_summaries(&scripts_dir_root, &scripts);
    let license = if slot.prefs.commercial_enabled {
        crate::license::evaluate_license_with_pubkey(
            slot.prefs.trial_started_at,
            &slot.prefs.license_key,
            crate::license::clock_unix_secs(),
            &slot.prefs.license_pubkey,
        )
    } else {
        crate::license::LicenseSummary::unrestricted()
    };
    StateBody {
        runtime: state_runtime(slot),
        commercial_enabled: slot.prefs.commercial_enabled,
        license,
        prefs: PrefsBody {
            bypass: slot.hub.bypass_text(),
            rules: slot.hub.rules_text(),
            rule_groups: slot.hub.rule_groups(),
            scripts,
            script_summaries,
            upstream: slot.hub.upstream_text(),
            proxy_auth: slot.hub.proxy_auth_text(),
            allow_hosts: slot.hub.allow_hosts_text(),
            allow_hosts_strict: slot.hub.allow_hosts_strict(),
            allow_hosts_locked: slot.hub.allow_hosts_locked(),
            ssl_keylog_path: slot.hub.ssl_keylog_path(),
            ssl_keylog_locked: slot.hub.ssl_keylog_locked(),
            rules_enabled: slot.hub.rules_enabled(),
            breaks_enabled: slot.hub.breaks_enabled(),
            show_tunnels: slot.hub.tunnel_failures_shown(),
            relay_accept: slot.hub.relay_accepts(),
            relay_url: slot.prefs.relay_url.clone(),
            update_mirror_url: slot.prefs.update_mirror_url.clone(),
            timeouts: slot.hub.timeouts(),
            max_body_mb: slot.hub.max_body_mb(),
            active_profile: slot.prefs.active_profile.clone(),
            filter: slot.prefs.filter.clone(),
            saved_profiles: slot.prefs.saved_profiles.clone(),
            profile_history: slot.prefs.profile_history.clone(),
            watch_rules: slot.prefs.watch_rules.clone(),
            redact_export: slot.prefs.redact_export,
            redact_strict: slot.prefs.redact_strict,
            redact_fields: slot.prefs.redact_fields.clone(),
            config_error,
            config_path,
        },
    }
}

fn break_side_name(side: BreakSide) -> &'static str {
    match side {
        BreakSide::Response => "response",
        BreakSide::Request => "request",
    }
}

pub(super) fn state_value(slot: &mut Slot) -> Value {
    state_value_from(&state_of(slot))
}

pub(super) fn state_value_from(body: &StateBody) -> Value {
    serde_json::to_value(body).unwrap_or(json!({}))
}

pub(super) fn state_lite_value(slot: &mut Slot) -> Value {
    let (config_error, config_path) = config_status(slot);
    let body = StateLiteBody {
        runtime: state_runtime(slot),
        prefs: PrefsLiteBody {
            proxy_auth: slot.hub.proxy_auth_text(),
            allow_hosts: slot.hub.allow_hosts_text(),
            allow_hosts_strict: slot.hub.allow_hosts_strict(),
            allow_hosts_locked: slot.hub.allow_hosts_locked(),
            ssl_keylog_path: slot.hub.ssl_keylog_path(),
            ssl_keylog_locked: slot.hub.ssl_keylog_locked(),
            rules_enabled: slot.hub.rules_enabled(),
            breaks_enabled: slot.hub.breaks_enabled(),
            show_tunnels: slot.hub.tunnel_failures_shown(),
            relay_accept: slot.hub.relay_accepts(),
            config_error,
            config_path,
        },
    };
    serde_json::to_value(&body).unwrap_or(json!({}))
}

pub(super) fn flow_list_paged(
    hub: &Hub,
    filter: &str,
    before_id: Option<u64>,
    limit: Option<usize>,
) -> Value {
    let page_limit = limit.unwrap_or(LIST_CAP).clamp(1, LIST_CAP);
    // `finish` reads spilled bodies and must not run under the session lock.
    let plan = hub.with_session(|session| session.plan_filter(filter));
    let matched = plan.finish();
    let total_matching = matched.len();
    let (window_ids, start): (Vec<u64>, usize) = match before_id {
        None => {
            let start = total_matching.saturating_sub(page_limit);
            (matched[start..].iter().map(|&(id, _)| id).collect(), start)
        }
        Some(cursor) => {
            let eligible: Vec<u64> = matched
                .iter()
                .filter_map(|&(id, _)| (id < cursor).then_some(id))
                .collect();
            let start = eligible.len().saturating_sub(page_limit);
            (eligible[start..].to_vec(), start)
        }
    };
    let has_more_older = start > 0;
    let oldest_id = window_ids.first().copied();
    let (session_total, session_epoch, rows) = hub.with_session(|session| {
        let rows = window_ids
            .iter()
            .filter_map(|id| session.get(*id).map(flow_summary))
            .collect::<Vec<_>>();
        (session.len(), session.session_epoch(), rows)
    });
    json!({
        "total": total_matching,
        "total_matching": total_matching,
        "session_total": session_total,
        "session_epoch": session_epoch,
        "omitted": start,
        "has_more_older": has_more_older,
        "oldest_id": oldest_id,
        "flows": rows,
    })
}

fn conn_info_json(conn: &session::ConnInfo) -> Value {
    json!({
        "dns_ms": conn.dns_ms,
        "tcp_ms": conn.tcp_ms,
        "tls_ms": conn.tls_ms,
        "reused": conn.reused,
        "server_addr": conn.server_addr,
        "tls_version": conn.tls_version,
        "client_cert": conn.client_cert,
        "dialed_before_start": conn.dialed_before_start,
    })
}

fn rule_hits_json(hits: &[crate::session::RuleHit]) -> Value {
    Value::Array(
        hits.iter()
            .map(|hit| {
                json!({
                    "group": hit.group_name,
                    "line": hit.line_no,
                    "verb": hit.verb,
                })
            })
            .collect(),
    )
}

fn flow_summary(flow: &Flow) -> Value {
    let grpc_status = zniff_core::grpc::grpc_status(flow);
    let grpc_message = zniff_core::grpc::grpc_message(flow);
    let is_grpc = zniff_core::grpc::is_grpc_flow(flow);
    json!({
        "id": flow.id,
        "method": flow.method,
        "host": flow.host,
        "path": flow.path,
        "status": flow.status,
        "grpc_status": grpc_status,
        "grpc_message": grpc_message,
        "is_grpc": is_grpc,
        "error": flow.error,
        "protocol": flow.protocol.label(),
        "client_ip": flow.client_ip,
        "conn_info": conn_info_json(&flow.conn_info),
        "response_bytes": flow.res_bytes() as u64,
        "relay": flow.relay_source().map(session::relay_short).unwrap_or_default(),
        "rev": flow.rev,
        "relay_source": flow.relay_source(),
        "url": flow.url,
        "pinned": flow.pinned,
        "color": flow.color(),
        "rule_hit": flow.rule_hit,
        "rule_hits": rule_hits_json(&flow.rule_hits),
        "comment": flow.comment,
        "started_ms": unix_millis(flow.started),
        "response_ms": flow.response_at.map(unix_millis),
        "finished_ms": flow.finished_at.map(unix_millis),
        "request_bytes": flow.req_bytes() as u64,
    })
}

pub(super) fn unix_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) async fn flow_detail(hub: &Hub, id: u64) -> Option<Value> {
    let deferred = hub.with_session(|session| session.deferred_hydration(id))?;
    let flow = deferred.hydrate();
    let (request_body, request_body_b64, request_truncated, request_binary) =
        preview(&flow.request_body);
    let (response_body, response_body_b64, response_truncated, response_binary) =
        preview(&flow.response_body);
    let grpc_status = zniff_core::grpc::grpc_status(&flow);
    let grpc_message = zniff_core::grpc::grpc_message(&flow);
    let mut detail = json!({
        "id": flow.id,
        "rev": flow.rev,
        "method": flow.method,
        "url": flow.url,
        "host": flow.host,
        "path": flow.path,
        "status": flow.status,
        "grpc_status": grpc_status,
        "grpc_message": grpc_message,
        "error": flow.error,
        "protocol": flow.protocol.label(),
        "client_ip": flow.client_ip,
        "conn_info": conn_info_json(&flow.conn_info),
        "rule_hit": flow.rule_hit,
        "rule_hits": rule_hits_json(&flow.rule_hits),
        "relay": flow.relay_source().map(session::relay_short).unwrap_or_default(),
        "request_headers": pairs(&flow.request_headers),
        "response_headers": pairs(&flow.response_headers),
        "response_trailers": pairs(flow.response_trailers()),
        "request_body": request_body,
        "request_body_b64": request_body_b64,
        "request_truncated": request_truncated || flow.request_truncated,
        "request_binary": request_binary,
        "request_encoding_error": flow.request_encoding_error(),
        "request_expired": flow.request_expired(),
        "response_body": response_body,
        "response_body_b64": response_body_b64,
        "response_truncated": response_truncated || flow.response_truncated,
        "response_binary": response_binary,
        "response_encoding_error": flow.response_encoding_error(),
        "response_expired": flow.response_expired(),
        "messages_truncated": flow.messages_truncated,
        "messages": flow.messages.iter().map(|message| json!({
            "direction": match message.direction {
                Direction::Response => "response",
                Direction::Request => "request",
            },
            "kind": message.kind,
            "text": message.text,
        })).collect::<Vec<_>>(),
    });
    let inspect = hub.inspect_flow_for_web(&flow).await.unwrap_or_default();
    if let Some(obj) = detail.as_object_mut() {
        obj.insert(
            "inspect".to_string(),
            json!({
                "overview": inspect.overview,
                "request": inspect.request,
                "response": inspect.response,
            }),
        );
    }
    Some(detail)
}

pub(super) fn redact_options_for_target(
    prefs: &WebPrefs,
    target: &str,
) -> crate::share::RedactOptions {
    let enabled = match query_value_opt(target, "redact").as_deref() {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => prefs.redact_export,
    };
    let strict_override = match query_value_opt(target, "redact_strict").as_deref() {
        Some("1" | "true") => Some(true),
        Some("0" | "false") => Some(false),
        _ => None,
    };
    let fields =
        query_value_opt(target, "redact_fields").unwrap_or_else(|| prefs.redact_fields.clone());
    let mut opts = crate::share::RedactOptions::new(enabled, &fields);
    if let Some(strict) = strict_override {
        opts.strict = strict;
    } else if prefs.redact_strict {
        opts.strict = true;
    }
    opts
}

fn body_extension_for_mime(content_type: &str) -> &'static str {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mime.as_str() {
        "application/json" | "text/json" => "json",
        "text/html" | "application/xhtml+xml" => "html",
        "application/xml" | "text/xml" => "xml",
        "text/plain" | "text/event-stream" => "txt",
        "text/csv" => "csv",
        "text/css" => "css",
        "text/javascript" | "application/javascript" | "application/x-javascript" => "js",
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "application/pdf" => "pdf",
        "application/wasm" => "wasm",
        "application/zip" => "zip",
        _ if mime.ends_with("+json") => "json",
        _ if mime.ends_with("+xml") => "xml",
        _ if mime.starts_with("text/") => "txt",
        _ => "bin",
    }
}

pub(super) fn flow_body_reply(hub: &Hub, id: u64, redact: &crate::share::RedactOptions) -> Reply {
    let Some(mut flow) = hub.with_session(|session| session.hydrated(id)) else {
        return json_reply(404, "Not Found", &json!({"error": "not found"}));
    };
    if redact.enabled {
        let (sanitized, _) = crate::share::redact_flow(&flow, redact);
        flow = sanitized;
    }
    let raw_ct = crate::present::content_type(&flow.response_headers)
        .unwrap_or("")
        .replace(['\r', '\n'], "")
        .trim()
        .to_string();
    let content_type = if raw_ct.is_empty() {
        std::borrow::Cow::Borrowed("application/octet-stream")
    } else {
        std::borrow::Cow::Owned(raw_ct)
    };
    let ext = body_extension_for_mime(&content_type);
    Reply {
        status: 200,
        reason: "OK",
        content_type,
        attachment: Some(format!("flow-{id}.{ext}")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: flow.response_body,
    }
}

pub(super) fn export_har_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
) -> Reply {
    let value = hub.export_har_matching_with_redact(filter, redact);
    let body = serde_json::to_vec_pretty(&value).unwrap_or_else(|_| b"{}".to_vec());
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed("application/json; charset=utf-8"),
        attachment: Some(format!("zniff-{secs}.har")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn export_openapi_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    yaml: bool,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let plans = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| session.deferred_hydration(id))
            .collect::<Vec<_>>()
    });
    let flows: Vec<_> = plans
        .into_iter()
        .map(crate::session::DeferredFlowHydration::hydrate)
        .collect();
    let (body, content_type, ext) = if yaml {
        (
            crate::openapi::build_openapi_yaml(&flows, redact).into_bytes(),
            "application/yaml; charset=utf-8",
            "yaml",
        )
    } else {
        (
            crate::openapi::build_openapi_json(&flows, redact).into_bytes(),
            "application/json; charset=utf-8",
            "json",
        )
    };
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed(content_type),
        attachment: Some(format!("zniff-{secs}.openapi.{ext}")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn export_collection_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    format: crate::collections::CollectionFormat,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let plans = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| {
                let flow = session.get(id)?;
                if flow.protocol == crate::session::Protocol::Tunnel
                    || flow.method.eq_ignore_ascii_case("CONNECT")
                    || (!flow.url.starts_with("http://") && !flow.url.starts_with("https://"))
                {
                    return None;
                }
                let flow = flow.clone();
                let req_plan = (flow.request_body.is_empty() && flow.request_spill.is_some())
                    .then(|| session.plan_body_read(id, Direction::Request))
                    .flatten();
                Some((flow, req_plan))
            })
            .collect::<Vec<_>>()
    });
    let flows: Vec<_> = plans
        .into_iter()
        .map(|(mut flow, req_plan)| {
            if let Some(plan) = req_plan {
                let bytes = plan.finish();
                if bytes.is_empty() {
                    if let Some(sref) = flow.request_spill {
                        flow.set_request_expired(Some(sref.len as usize));
                    }
                } else {
                    flow.request_body = bytes;
                }
            }
            flow
        })
        .collect();
    let body = crate::collections::build_collection(&flows, redact, format).into_bytes();
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed(format.content_type()),
        attachment: Some(format!("zniff-{secs}.{}", format.file_suffix())),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn export_pcap_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let plans = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| session.deferred_hydration(id))
            .collect::<Vec<_>>()
    });
    let flows: Vec<_> = plans
        .into_iter()
        .map(crate::session::DeferredFlowHydration::hydrate)
        .collect();
    let body = crate::pcap::export_pcap_with_redact(&flows, redact);
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed("application/vnd.tcpdump.pcap"),
        attachment: Some(format!("zniff-{secs}.pcap")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body,
    }
}

pub(super) fn export_html_reply(
    hub: &Hub,
    filter: &str,
    redact: &crate::share::RedactOptions,
    zh: bool,
) -> Reply {
    let (matched, _) = hub.matching_ids(filter);
    let omitted = matched.len().saturating_sub(crate::share::FLOW_CAP);
    let plans = hub.with_session(|session| {
        matched[omitted..]
            .iter()
            .filter_map(|(id, _)| session.deferred_hydration(*id))
            .collect::<Vec<_>>()
    });
    let window_flows: Vec<_> = plans
        .into_iter()
        .map(crate::session::DeferredFlowHydration::hydrate)
        .collect();
    let (_, _, doc) = crate::share::document_window_with_redact(
        omitted,
        &window_flows,
        crate::clock::now(),
        filter,
        0,
        None,
        redact,
    );
    let page_html = crate::share::page(&doc, "", zh);
    let secs = crate::clock::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Reply {
        status: 200,
        reason: "OK",
        content_type: std::borrow::Cow::Borrowed("text/html; charset=utf-8"),
        attachment: Some(format!("zniff-{secs}.html")),
        location: None,
        encoding: None,
        vary_encoding: false,
        cache_control: "no-store",
        body: page_html.into_bytes(),
    }
}

fn pairs(headers: &[(String, String)]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|(name, value)| json!([name, value]))
            .collect(),
    )
}

fn preview(bytes: &[u8]) -> (String, Option<String>, bool, bool) {
    let truncated = bytes.len() > PREVIEW_CAP;
    let slice = if truncated {
        &bytes[..PREVIEW_CAP]
    } else {
        bytes
    };
    match std::str::from_utf8(slice) {
        Ok(valid) => (valid.to_string(), None, truncated, false),
        Err(err) if truncated && err.error_len().is_none() => {
            let valid = &slice[..err.valid_up_to()];
            (
                String::from_utf8_lossy(valid).into_owned(),
                None,
                true,
                false,
            )
        }
        Err(_) => (
            String::from_utf8_lossy(slice).into_owned(),
            Some(session::base64_encode(slice)),
            truncated,
            true,
        ),
    }
}
