//! Web console HTTP handlers and runtime helpers for `/api/pair*` and `/sync/*`.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use zniff_core::proxy::Hub;

use crate::desktop_hub::HubDesktopExt;
use crate::mobile_mdns::MDNS_SERVICE_TYPE;
use crate::mobile_sync::PairedDevicePublic;
use crate::mobile_sync::{
    MAX_SYNC_BATCH_BYTES, MAX_SYNC_BODY_BYTES, PAIR_TOKEN_TTL, PairingPayload, ca_fingerprint_hex,
};
use crate::mobile_sync_bridge::{
    handle_pair_exchange_http, handle_sync_body_get_http, handle_sync_body_post_http,
    handle_sync_body_post_with_device, handle_sync_flows_http, handle_sync_flows_with_device,
    handle_sync_rules_get_http, handle_sync_rules_put_with_device, json_bytes,
};

pub(crate) struct WebPairCtx {
    pub(crate) hub: Arc<Hub>,
    pub(crate) capture_ip: IpAddr,
    pub(crate) capture_port: u16,
    pub(crate) active_capture_port: Option<u16>,
    pub(crate) web_port: u16,
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) dev_mode: bool,
}

impl WebPairCtx {
    pub(crate) fn proxy_port(&self) -> u16 {
        self.active_capture_port.unwrap_or(self.capture_port)
    }
}

/// Mobile pairing exchange and `/sync/*` routes authenticate via `pair_token` /
/// `Bearer <device_token>` instead of `web_auth`, preserving strict 4-way credential isolation.
pub(crate) fn is_mobile_sync_path(web_prefix: &str, raw_target: &str) -> bool {
    let raw_path = raw_target.split('?').next().unwrap_or("/");
    let path = if web_prefix.is_empty() {
        raw_path
    } else if let Some(rest_path) = raw_path.strip_prefix(web_prefix)
        && rest_path.starts_with('/')
    {
        rest_path
    } else {
        return false;
    };
    matches!(
        path,
        "/api/pair/exchange" | "/sync/flows" | "/sync/body" | "/sync/rules"
    )
}

pub(crate) fn post_body_cap(path: &str) -> Option<usize> {
    match path {
        "/sync/flows" => Some(MAX_SYNC_BATCH_BYTES),
        "/sync/body" => Some(MAX_SYNC_BODY_BYTES),
        "/api/pair/exchange" => Some(64 * 1024),
        _ => None,
    }
}

pub(crate) fn requires_bearer_precheck(path: &str) -> bool {
    matches!(path, "/sync/flows" | "/sync/body")
}

pub(crate) fn candidate_pairing_ips(capture_ip: IpAddr, host_header: Option<&str>) -> Vec<String> {
    if capture_ip.is_loopback() {
        return vec!["127.0.0.1".to_string()];
    }
    let usable_addrs: Vec<_> = crate::lan_addrs::lan_addrs()
        .into_iter()
        .filter(|addr| crate::lan_addrs::lan_rank(addr) < 9)
        .collect();
    let mut ips = Vec::new();
    if let Some(ip) = crate::lan_addrs::routed_v4()
        .filter(|ip| !crate::lan_addrs::fake_ip(*ip))
        .filter(|ip| usable_addrs.is_empty() || usable_addrs.iter().any(|a| a.ip == *ip))
        .map(|ip| ip.to_string())
    {
        ips.push(ip);
    }
    for addr in usable_addrs {
        let s = addr.ip.to_string();
        if !ips.contains(&s) {
            ips.push(s);
        }
    }
    if ips.is_empty()
        && let Some(raw_host) = host_header
    {
        let clean = raw_host
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('[')
            .split([':', ']'])
            .next()
            .unwrap_or("")
            .trim();
        if !clean.is_empty() {
            ips.push(clean.to_string());
        }
    }
    if ips.is_empty() {
        ips.push("127.0.0.1".to_string());
    }
    crate::lan_addrs::order_usb_first_hosts(&ips)
}

pub(crate) fn begin_pairing_payload(
    ctx: &WebPairCtx,
    host_header: Option<&str>,
    ttl_secs: Option<u64>,
) -> PairingPayload {
    let ips = candidate_pairing_ips(ctx.capture_ip, host_header);
    let ttl = ttl_secs
        .map(|secs| Duration::from_secs(secs.clamp(1, 3600)))
        .unwrap_or(PAIR_TOKEN_TTL);
    ctx.hub
        .mobile_sync()
        .begin_pairing(ips, ctx.proxy_port(), ctx.web_port, &ctx.hub.ca, ttl)
}

pub(crate) fn route_get(
    hub: &Hub,
    path: &str,
    auth: Option<&str>,
) -> Option<(u16, &'static str, Vec<u8>)> {
    let sync = hub.mobile_sync();
    match path {
        "/api/pair" => {
            let active = sync.active_pairing().map(|payload| {
                let uri = payload.to_uri();
                json!({ "payload": payload, "pair_uri": uri })
            });
            Some((
                200,
                "OK",
                json_bytes(&json!({
                    "ok": true,
                    "active_pairing": active,
                    "paired_devices": sync.list_devices(),
                    "ca_fingerprint": ca_fingerprint_hex(&hub.ca),
                    "instance_id": sync.instance_id(),
                    "mdns_service": MDNS_SERVICE_TYPE,
                })),
            ))
        }
        "/sync/body" => Some(handle_sync_body_get_http(&sync, auth)),
        "/sync/rules" => Some(handle_sync_rules_get_http(hub, &sync, auth)),
        _ => None,
    }
}

pub(crate) fn route_post(
    ctx: &WebPairCtx,
    path: &str,
    host_header: Option<&str>,
    auth: Option<&str>,
    authed_device: Option<&PairedDevicePublic>,
    body: &[u8],
) -> Option<(u16, &'static str, Vec<u8>, bool)> {
    let sync = ctx.hub.mobile_sync();
    match path {
        "/api/pair" => {
            let ttl_secs = serde_json::from_slice::<Value>(body)
                .ok()
                .and_then(|v| v.get("ttl_secs").and_then(Value::as_u64));
            let payload = begin_pairing_payload(ctx, host_header, ttl_secs);
            let uri = payload.to_uri();
            ctx.hub.touch();
            Some((
                200,
                "OK",
                json_bytes(&json!({
                    "ok": true,
                    "pairing": payload,
                    "pair_uri": uri,
                    "paired_devices": sync.list_devices(),
                    "ca_fingerprint": ca_fingerprint_hex(&ctx.hub.ca),
                })),
                false,
            ))
        }
        "/api/pair/revoke" => {
            let Ok(value) = serde_json::from_slice::<Value>(body) else {
                return Some((
                    400,
                    "Bad Request",
                    json_bytes(&json!({"ok": false, "error": "need JSON"})),
                    false,
                ));
            };
            let device_id = value
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if device_id.is_empty() {
                return Some((
                    400,
                    "Bad Request",
                    json_bytes(&json!({"ok": false, "error": "need device_id"})),
                    false,
                ));
            }
            let revoked = sync.revoke_device(device_id);
            if revoked {
                ctx.hub.touch();
            }
            let (status, reason) = if revoked {
                (200, "OK")
            } else {
                (404, "Not Found")
            };
            let reply = if revoked {
                json!({ "ok": true, "revoked": true, "paired_devices": sync.list_devices() })
            } else {
                json!({
                    "ok": false,
                    "revoked": false,
                    "error": "device not found",
                    "paired_devices": sync.list_devices(),
                })
            };
            Some((status, reason, json_bytes(&reply), false))
        }
        "/api/pair/exchange" => {
            let (status, reason, bytes) =
                handle_pair_exchange_http(&ctx.hub, &sync, body, ctx.proxy_port(), ctx.web_port);
            Some((status, reason, bytes, false))
        }
        "/sync/flows" => {
            let (status, reason, bytes) = match authed_device {
                Some(device) => handle_sync_flows_with_device(&ctx.hub, &sync, device, body),
                None => handle_sync_flows_http(&ctx.hub, &sync, auth, body),
            };
            Some((status, reason, bytes, false))
        }
        "/sync/body" => {
            let (status, reason, bytes) = match authed_device {
                Some(device) => handle_sync_body_post_with_device(&ctx.hub, &sync, device, body),
                None => handle_sync_body_post_http(&ctx.hub, &sync, auth, body),
            };
            Some((status, reason, bytes, false))
        }
        _ => None,
    }
}

pub(crate) fn apply_sync_rules_put(
    ctx: &WebPairCtx,
    device: &PairedDevicePublic,
    body: &[u8],
) -> (
    u16,
    &'static str,
    Vec<u8>,
    Option<Vec<crate::config::SavedProfile>>,
) {
    let sync = ctx.hub.mobile_sync();
    let (status, reason, reply_bytes) =
        handle_sync_rules_put_with_device(&ctx.hub, &sync, device, body);
    if status != 200 {
        return (status, reason, reply_bytes, None);
    }
    let presets = sync.presets();
    if let Some(dir) = ctx.config_dir.as_ref() {
        let rules = ctx.hub.rules_text();
        let groups = ctx.hub.rule_groups();
        let bypass = ctx.hub.bypass_text();
        let enabled = ctx.hub.rules_enabled();
        let saved_presets = presets.clone();
        let _ = crate::config::update_mode(dir, ctx.dev_mode, move |cfg| {
            cfg.rules = rules;
            cfg.rule_groups = groups;
            cfg.bypass_hosts = bypass;
            cfg.rules_enabled = enabled;
            cfg.saved_profiles = saved_presets;
        });
    }
    (status, reason, reply_bytes, Some(presets))
}

pub(crate) fn request_deferred_mobile_body_if_missing(hub: &Hub, id: u64) {
    let missing = hub.with_session(|session| {
        session.get(id).is_some_and(|flow| {
            let req_missing = flow.req_bytes() > 0
                && flow.request_body.is_empty()
                && flow.request_spill.is_none()
                && flow.request_expired().is_none();
            let res_missing = flow.res_bytes() > 0
                && flow.response_body.is_empty()
                && flow.response_spill.is_none()
                && flow.response_expired().is_none();
            req_missing || res_missing
        })
    });
    if missing {
        let _ = hub.request_mobile_body(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ca::Ca;
    use crate::mobile_sync::{PairExchangeRequest, SyncFlowBatch, SyncFlowDelta};
    use crate::proxy::new_desktop_hub;
    use crate::session::{Direction, FlowDraft, Protocol};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn deferred_mobile_body_check_skips_spilled_and_queues_unfetched_without_hydration() {
        let dir =
            std::env::temp_dir().join(format!("zniff-web-mob-deferred-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ca = Arc::new(Ca::open(&dir).unwrap());
        let hub = Arc::new(new_desktop_hub(ca.clone()).unwrap());
        let sync = hub.mobile_sync();
        let paired = sync.begin_pairing(
            vec!["127.0.0.1".into()],
            8877,
            8080,
            &ca,
            Duration::from_secs(60),
        );
        let exch = sync
            .exchange_pairing(
                PairExchangeRequest {
                    pair_token: paired.pair_token,
                    pair_code: String::new(),
                    device_name: "Phone".into(),
                    platform: "ios".into(),
                },
                &ca,
                8877,
                8080,
            )
            .unwrap();
        let dev = sync.list_devices().into_iter().next().unwrap();
        assert_eq!(dev.device_id, exch.device_id);

        // 1. Spilled >16KB body lives on disk (request_spill.is_some(), request_body.is_empty()).
        let spilled_id = hub.with_session(|s| {
            let id = s.open(FlowDraft {
                protocol: Protocol::Http2,
                method: "POST".into(),
                host: "api.vicanso.dev".into(),
                path: "/big".into(),
                url: "https://api.vicanso.dev/big".into(),
                request_headers: vec![],
            });
            let big = vec![b'x'; 20 * 1024];
            s.append_body(id, Direction::Request, &big);
            s.set_response(id, 200, vec![], None);
            s.mark_finished(id);
            assert!(s.get(id).unwrap().request_spill.is_some());
            assert!(s.get(id).unwrap().request_body.is_empty());
            id
        });
        let ack = sync.apply_flow_batch(
            &hub,
            &dev,
            SyncFlowBatch {
                flows: vec![SyncFlowDelta {
                    id: 901,
                    host: "api.vicanso.dev".into(),
                    path: "/deferred".into(),
                    url: "https://api.vicanso.dev/deferred".into(),
                    method: "POST".into(),
                    request_bytes: 512,
                    request_body_deferred: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let missing_id = ack.local_ids[0];
        assert!(sync.pending_bodies(&dev.device_id).is_empty());

        request_deferred_mobile_body_if_missing(&hub, spilled_id);
        assert!(sync.pending_bodies(&dev.device_id).is_empty());

        request_deferred_mobile_body_if_missing(&hub, missing_id);
        assert_eq!(sync.pending_bodies(&dev.device_id), vec![901]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
