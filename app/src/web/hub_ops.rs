use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::http::{header, json_reply};
use super::state_export::state_value;
use super::{Head, Reply, Slot, lock, web_pair_ctx};
use crate::proxy::{BreakDecision, Hub, HubDesktopExt, ReplayOverride};
use crate::session;

pub(super) async fn hub_dispatch(slot: &Mutex<Slot>, head: &Head, value: Value) -> Reply {
    let op = value
        .get("op")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if matches!(op.as_str(), "replay" | "replay_batch" | "send_composed") {
        let hub = Arc::clone(&lock(slot).hub);
        return replay_dispatch(hub, &op, &value).await;
    }
    let mut guard = lock(slot);
    if op == "begin_share" {
        return begin_share_op(&mut guard, head, &value);
    }
    sync_hub_op(&mut guard, &op, &value)
}

fn persist_slot_config(
    slot: &Slot,
    change: impl FnOnce(&mut crate::config::Config),
) -> Option<String> {
    let dir = slot.prefs.config_dir.as_ref()?;
    match crate::config::update_mode(dir, slot.prefs.dev_mode, change) {
        Ok(()) => None,
        Err(err) => {
            eprintln!("zniff: config save failed: {err}");
            Some(err.to_string())
        }
    }
}

fn save_inline_mock_op(
    slot: &mut Slot,
    value: &Value,
    save_error: &mut Option<String>,
) -> std::result::Result<(String, String), Box<Reply>> {
    let host = value
        .get("host")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let path = value.get("path").and_then(Value::as_str).unwrap_or("");
    let flow_id = json_id(value).unwrap_or(0);
    let status = value
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|c| u16::try_from(c).ok())
        .filter(|c| (100..600).contains(c))
        .ok_or_else(|| {
            Box::new(json_reply(
                400,
                "Bad Request",
                &json!({"error": "invalid status"}),
            ))
        })?;
    let edited_headers = json_headers(value.get("headers")).unwrap_or_default();
    let original_headers = json_headers(value.get("original_headers")).unwrap_or_default();
    let body_bytes = json_body(value).unwrap_or_default();
    let base_dir = slot
        .prefs
        .config_dir
        .clone()
        .unwrap_or_else(crate::ca::data_dir);
    let input = crate::inline_mock_io::InlineMockSaveInput {
        host,
        path,
        flow_id,
        status,
        edited_headers: &edited_headers,
        original_headers: &original_headers,
        body_bytes: &body_bytes,
    };
    let (target, next_rules) =
        crate::inline_mock_io::persist_inline_mock_files(&base_dir, &slot.hub.rules_text(), &input)
            .map_err(|err| {
                Box::new(json_reply(
                    500,
                    "Internal Server Error",
                    &json!({"error": err.to_string()}),
                ))
            })?;
    slot.hub.set_rules(&next_rules);
    slot.hub.set_rules_enabled(true);
    *save_error = persist_slot_config(slot, |cfg| {
        cfg.rules = next_rules.clone();
        cfg.rules_enabled = true;
    });
    Ok((target.display().to_string(), next_rules))
}

fn apply_set_ssl_keylog_path(
    slot: &mut Slot,
    value: &Value,
    save_error: &mut Option<String>,
) -> std::result::Result<(), Box<Reply>> {
    let raw = value
        .get("path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| json_text(value));
    if let Err(err) = slot.hub.set_ssl_keylog_path(&raw) {
        let (status, reason) = if slot.hub.ssl_keylog_locked() {
            (403, "Forbidden")
        } else {
            (400, "Bad Request")
        };
        return Err(Box::new(json_reply(status, reason, &json!({"error": err}))));
    }
    let stored = slot.hub.ssl_keylog_path();
    *save_error = persist_slot_config(slot, |cfg| cfg.ssl_keylog_path = stored);
    Ok(())
}

fn apply_config_hub_op(
    slot: &mut Slot,
    op: &str,
    value: &Value,
    save_error: &mut Option<String>,
) -> Option<std::result::Result<(), Box<Reply>>> {
    match op {
        "set_bypass" => {
            let text = json_text(value);
            slot.hub.set_bypass(&text);
            *save_error = persist_slot_config(slot, |cfg| cfg.bypass_hosts = text);
        }
        "set_rules" => {
            let text = json_text(value);
            slot.hub.set_rules(&text);
            *save_error = persist_slot_config(slot, |cfg| cfg.rules = text);
        }
        "set_rule_groups" => {
            let Some(raw_groups) = value.get("groups") else {
                return Some(Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": "need groups"}),
                ))));
            };
            let Ok(groups) =
                serde_json::from_value::<Vec<crate::config::RuleGroup>>(raw_groups.clone())
            else {
                return Some(Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": "invalid groups"}),
                ))));
            };
            let groups = crate::config::sanitize_rule_groups(groups);
            slot.hub.set_rule_groups(&groups);
            *save_error = persist_slot_config(slot, |cfg| cfg.rule_groups = groups);
        }
        "set_upstream" => {
            let text = json_text(value);
            slot.hub.set_upstream(&text);
            *save_error = persist_slot_config(slot, |cfg| cfg.upstream_proxy = text);
        }
        "set_timeouts" => {
            let parsed = value
                .get("timeouts")
                .cloned()
                .and_then(|v| serde_json::from_value::<crate::config::ProxyTimeouts>(v).ok())
                .unwrap_or_else(|| slot.hub.timeouts())
                .sanitized();
            slot.hub.set_timeouts(parsed);
            *save_error = persist_slot_config(slot, |cfg| cfg.timeouts = parsed);
        }
        "set_max_body_mb" => {
            let raw_mb = value
                .get("max_body_mb")
                .or_else(|| value.get("value"))
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, u64::from(u8::MAX)) as u8)
                .unwrap_or_else(|| slot.hub.max_body_mb());
            let mb = slot.hub.set_max_body_mb(raw_mb);
            *save_error = persist_slot_config(slot, |cfg| cfg.max_body_mb = mb);
        }
        "set_proxy_auth" => {
            let text = json_text(value);
            slot.hub.set_proxy_auth(&text);
            let trimmed = text.trim().to_string();
            *save_error = persist_slot_config(slot, |cfg| cfg.proxy_auth = trimmed);
        }
        "set_allow_hosts" => {
            let text = json_text(value);
            if let Err(err) = slot.hub.set_allow_hosts(&text) {
                return Some(Err(Box::new(json_reply(
                    403,
                    "Forbidden",
                    &json!({"error": err}),
                ))));
            }
            let trimmed = slot.hub.allow_hosts_text();
            *save_error = persist_slot_config(slot, |cfg| cfg.allow_hosts = trimmed);
        }
        "set_ssl_keylog_path" => {
            if let Err(err) = apply_set_ssl_keylog_path(slot, value, save_error) {
                return Some(Err(err));
            }
        }
        "reset_allow_denied" => slot.hub.reset_allow_denied(),
        "set_relay_token" => {
            let text = json_text(value);
            slot.hub.set_relay_token(&text);
            let trimmed = text.trim().to_string();
            *save_error = persist_slot_config(slot, |cfg| cfg.relay_token = trimmed);
        }
        "set_relay_url" => {
            let text = json_text(value).trim().to_string();
            slot.prefs.relay_url = text.clone();
            *save_error = persist_slot_config(slot, |cfg| cfg.relay_url = text);
        }
        "set_update_mirror" => {
            let raw = json_text(value);
            let normalized = match crate::config::normalize_update_mirror_url(&raw) {
                Ok(v) => v,
                Err(err) => {
                    return Some(Err(Box::new(json_reply(
                        400,
                        "Bad Request",
                        &json!({"error": err}),
                    ))));
                }
            };
            slot.prefs.update_mirror_url = normalized.clone();
            *save_error = persist_slot_config(slot, |cfg| cfg.update_mirror_url = normalized);
        }
        "activate_license" => {
            let raw = value
                .get("license_key")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = raw.trim().to_string();
            let summary = crate::license::evaluate_license_with_pubkey(
                slot.prefs.trial_started_at,
                &trimmed,
                crate::license::clock_unix_secs(),
                &slot.prefs.license_pubkey,
            );
            if summary.tier != crate::license::LicenseTier::ProLicensed {
                let err = summary
                    .invalid_error
                    .clone()
                    .unwrap_or_else(|| "Invalid license key".to_string());
                return Some(Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": err, "license": summary}),
                ))));
            }
            slot.prefs.license_key = trimmed.clone();
            *save_error = persist_slot_config(slot, |cfg| cfg.license_key = trimmed);
        }
        "deactivate_license" => {
            slot.prefs.license_key.clear();
            *save_error = persist_slot_config(slot, |cfg| cfg.license_key.clear());
        }
        "set_filter" => {
            let text = json_text(value);
            slot.prefs.filter = text.clone();
            *save_error = persist_slot_config(slot, |cfg| cfg.filter = text);
        }
        "set_active_profile" => {
            let name = json_text(value).trim().to_string();
            slot.prefs.active_profile = name.clone();
            *save_error = persist_slot_config(slot, |cfg| cfg.active_profile = name);
        }
        _ => return None,
    }
    Some(Ok(()))
}

fn apply_select_profile(
    slot: &mut Slot,
    value: &Value,
    save_error: &mut Option<String>,
) -> std::result::Result<(), Box<Reply>> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| json_text(value));
    let trimmed = name.trim();
    if let Some(found) = slot
        .prefs
        .saved_profiles
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(trimmed))
        .cloned()
    {
        slot.prefs.active_profile = found.name.clone();
        slot.prefs.filter = found.filter.clone();
        slot.hub.set_bypass(&found.bypass_hosts);
        slot.hub.set_rules(&found.rules);
        slot.hub.set_upstream(&found.upstream_proxy);
        slot.hub.set_rules_enabled(found.rules_enabled);
        slot.hub.set_breaks_enabled(found.breaks_enabled);
        slot.hub
            .set_show_tunnel_failures(found.show_tunnel_failures);
        *save_error = persist_slot_config(slot, |cfg| {
            cfg.active_profile = found.name;
            cfg.filter = found.filter;
            cfg.bypass_hosts = found.bypass_hosts;
            cfg.rules = found.rules;
            cfg.upstream_proxy = found.upstream_proxy;
            cfg.rules_enabled = found.rules_enabled;
            cfg.breaks_enabled = found.breaks_enabled;
            cfg.show_tunnel_failures = found.show_tunnel_failures;
        });
        Ok(())
    } else if trimmed.is_empty() {
        slot.prefs.active_profile.clear();
        *save_error = persist_slot_config(slot, |cfg| cfg.active_profile.clear());
        Ok(())
    } else {
        Err(Box::new(json_reply(
            404,
            "Not Found",
            &json!({"error": "profile not found"}),
        )))
    }
}

fn apply_reset_broken_config(slot: &Slot) -> Option<Reply> {
    let dir = slot.prefs.config_dir.as_ref()?;
    let mut current = crate::config::Config::default_for(slot.prefs.dev_mode);
    current.listen_port = slot.capture_port;
    current.listen_all = slot.capture_ip.is_unspecified();
    current.bypass_hosts = slot.hub.bypass_text();
    current.rules = slot.hub.rules_text();
    current.rule_groups = slot.hub.rule_groups();
    current.upstream_proxy = slot.hub.upstream_text();
    current.proxy_auth = slot.hub.proxy_auth_text();
    current.rules_enabled = slot.hub.rules_enabled();
    current.breaks_enabled = slot.hub.breaks_enabled();
    current.show_tunnel_failures = slot.hub.tunnel_failures_shown();
    current.relay_accept = slot.hub.relay_accepts();
    current.relay_url = slot.prefs.relay_url.clone();
    current.update_mirror_url = slot.prefs.update_mirror_url.clone();
    current.trial_started_at = slot.prefs.trial_started_at;
    current.license_key = slot.prefs.license_key.clone();
    current.active_profile = slot.prefs.active_profile.clone();
    current.filter = slot.prefs.filter.clone();
    current.saved_profiles = slot.prefs.saved_profiles.clone();
    current.profile_history = slot.prefs.profile_history.clone();
    current.redact_export = slot.prefs.redact_export;
    current.redact_strict = slot.prefs.redact_strict;
    current.redact_fields = slot.prefs.redact_fields.clone();
    Some(
        match crate::config::backup_and_reset_mode(dir, slot.prefs.dev_mode, &current) {
            Ok(backup) => json_reply(
                200,
                "OK",
                &json!({"ok": true, "backup": backup.display().to_string()}),
            ),
            Err(err) => json_reply(
                500,
                "Internal Server Error",
                &json!({"error": err.to_string()}),
            ),
        },
    )
}

fn require_json_id(value: &Value) -> std::result::Result<u64, Box<Reply>> {
    json_id(value)
        .ok_or_else(|| Box::new(json_reply(400, "Bad Request", &json!({"error": "need id"}))))
}

fn apply_sync_profiles(slot: &mut Slot, value: &Value, save_error: &mut Option<String>) {
    if let Some(raw_saved) = value.get("saved_profiles")
        && let Ok(mut saved) =
            serde_json::from_value::<Vec<crate::config::SavedProfile>>(raw_saved.clone())
    {
        saved.truncate(16);
        slot.prefs.saved_profiles = saved;
    }
    if let Some(raw_hist) = value.get("profile_history")
        && let Ok(mut hist) =
            serde_json::from_value::<Vec<crate::config::SavedProfile>>(raw_hist.clone())
    {
        hist.truncate(10);
        slot.prefs.profile_history = hist;
    }
    if let Some(active) = value.get("active_profile").and_then(Value::as_str) {
        slot.prefs.active_profile = active.trim().to_string();
    }
    let saved_next = slot.prefs.saved_profiles.clone();
    slot.hub.set_mobile_presets(&saved_next);
    let hist_next = slot.prefs.profile_history.clone();
    let active_next = slot.prefs.active_profile.clone();
    *save_error = persist_slot_config(slot, |cfg| {
        cfg.saved_profiles = saved_next;
        cfg.profile_history = hist_next;
        cfg.active_profile = active_next;
    });
}

fn apply_set_watch_rules(
    slot: &mut Slot,
    value: &Value,
    save_error: &mut Option<String>,
) -> std::result::Result<(), Box<Reply>> {
    let Some(raw_rules) = value.get("rules") else {
        return Err(Box::new(json_reply(
            400,
            "Bad Request",
            &json!({"error": "need rules"}),
        )));
    };
    let Ok(parsed) = serde_json::from_value::<Vec<crate::config::WatchRule>>(raw_rules.clone())
    else {
        return Err(Box::new(json_reply(
            400,
            "Bad Request",
            &json!({"error": "invalid watch_rules"}),
        )));
    };
    let cleaned = crate::config::sanitize_watch_rules(parsed);
    slot.prefs.watch_rules = cleaned.clone();
    *save_error = persist_slot_config(slot, |cfg| cfg.watch_rules = cleaned);
    Ok(())
}

fn apply_watch_webhook(value: &Value) -> std::result::Result<(), Box<Reply>> {
    let Some(raw_url) = value.get("url").and_then(Value::as_str) else {
        return Err(Box::new(json_reply(
            400,
            "Bad Request",
            &json!({"error": "need loopback url"}),
        )));
    };
    let Some(normalized) = crate::rules::parse_loopback_watch_webhook_url(raw_url) else {
        return Err(Box::new(json_reply(
            400,
            "Bad Request",
            &json!({"error": "webhook URL must target loopback http(s):// host"}),
        )));
    };
    let payload = value.get("payload").cloned().unwrap_or(Value::Null);
    crate::webhook::spawn_watch_webhook(normalized, payload);
    Ok(())
}

fn apply_profile_and_toggle_op(
    slot: &mut Slot,
    op: &str,
    value: &Value,
    save_error: &mut Option<String>,
) -> Option<std::result::Result<(), Box<Reply>>> {
    match op {
        "select_profile" => {
            if let Err(reply) = apply_select_profile(slot, value, save_error) {
                return Some(Err(reply));
            }
        }
        "delete_profile" => {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = name.trim();
            slot.prefs
                .saved_profiles
                .retain(|item| !item.name.eq_ignore_ascii_case(trimmed));
            if slot.prefs.active_profile.eq_ignore_ascii_case(trimmed) {
                slot.prefs.active_profile.clear();
            }
            let saved_next = slot.prefs.saved_profiles.clone();
            slot.hub.set_mobile_presets(&saved_next);
            let active_next = slot.prefs.active_profile.clone();
            *save_error = persist_slot_config(slot, |cfg| {
                cfg.saved_profiles = saved_next;
                cfg.active_profile = active_next;
            });
        }
        "sync_profiles" => apply_sync_profiles(slot, value, save_error),
        "set_watch_rules" => {
            if let Err(reply) = apply_set_watch_rules(slot, value, save_error) {
                return Some(Err(reply));
            }
        }
        "watch_webhook" => {
            if let Err(reply) = apply_watch_webhook(value) {
                return Some(Err(reply));
            }
        }
        "set_redact" => {
            if let Some(on) = json_flag(value) {
                slot.prefs.redact_export = on;
            }
            if let Some(strict) = value.get("strict").and_then(Value::as_bool) {
                slot.prefs.redact_strict = strict;
            }
            if let Some(fields) = value
                .get("fields")
                .or_else(|| value.get("text"))
                .and_then(Value::as_str)
            {
                slot.prefs.redact_fields = fields.to_string();
            }
            let on = slot.prefs.redact_export;
            let strict = slot.prefs.redact_strict;
            let fields = slot.prefs.redact_fields.clone();
            *save_error = persist_slot_config(slot, |cfg| {
                cfg.redact_export = on;
                cfg.redact_strict = strict;
                cfg.redact_fields = fields;
            });
        }
        "set_rules_enabled"
        | "set_breaks_enabled"
        | "set_show_tunnel_failures"
        | "set_relay_accept" => {
            let Some(on) = json_flag(value) else {
                return Some(Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": "need on"}),
                ))));
            };
            match op {
                "set_rules_enabled" => {
                    slot.hub.set_rules_enabled(on);
                    *save_error = persist_slot_config(slot, |cfg| cfg.rules_enabled = on);
                }
                "set_breaks_enabled" => {
                    slot.hub.set_breaks_enabled(on);
                    *save_error = persist_slot_config(slot, |cfg| cfg.breaks_enabled = on);
                }
                "set_show_tunnel_failures" => {
                    slot.hub.set_show_tunnel_failures(on);
                    *save_error = persist_slot_config(slot, |cfg| cfg.show_tunnel_failures = on);
                }
                _ => {
                    slot.hub.set_relay_accept(on);
                    *save_error = persist_slot_config(slot, |cfg| cfg.relay_accept = on);
                }
            }
        }
        "reset_broken_config" => {
            if let Some(reply) = apply_reset_broken_config(slot) {
                return Some(Err(Box::new(reply)));
            }
        }
        _ => return None,
    }
    Some(Ok(()))
}

fn apply_session_hub_op(
    slot: &mut Slot,
    op: &str,
    value: &Value,
) -> std::result::Result<(), Box<Reply>> {
    match op {
        "set_pinned" => {
            let id = require_json_id(value)?;
            let Some(on) = json_flag(value) else {
                return Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": "need on"}),
                )));
            };
            slot.hub.set_pinned(id, on);
        }
        "color" => {
            let id = require_json_id(value)?;
            let color = parse_hub_color_arg(value)?;
            slot.hub.set_color(id, color);
        }
        "set_comment" => {
            let id = require_json_id(value)?;
            slot.hub.set_comment(id, json_text(value));
        }
        "clear" => slot.hub.clear_session(),
        "clear_undoable" => {
            slot.hub.clear_session_with_undo();
        }
        "undo_clear" => {
            slot.hub.undo_clear_session();
        }
        "expire_clear_undo" => {
            slot.hub.expire_clear_undo();
        }
        "clear_unpinned" => {
            slot.hub.clear_unpinned();
        }
        "add_marker" => {
            slot.hub.add_marker(json_text(value));
        }
        "remove_marker" => {
            let _ = slot.hub.remove_marker(require_json_id(value)?);
        }
        "rename_marker" => {
            let id = require_json_id(value)?;
            slot.hub.rename_marker(id, json_text(value));
        }
        "resolve_break" => {
            slot.hub.resolve_break(BreakDecision {
                drop: value.get("drop").and_then(Value::as_bool).unwrap_or(false),
                headers: json_headers(value.get("headers")),
                body: json_body(value),
                status: value
                    .get("status")
                    .and_then(Value::as_u64)
                    .and_then(|code| u16::try_from(code).ok()),
            });
        }
        "resolve_all_breaks" => {
            let _ = slot.hub.resolve_all_breaks();
        }
        "promote_break" => {
            let _ = slot.hub.promote_break(require_json_id(value)?);
        }
        "touch_break" => slot.hub.touch_break(),
        "end_share" => {
            if let Some(handle) = slot.relay_push.take() {
                handle.stop();
            }
            slot.hub.end_share();
        }
        "import_har" => {
            let document = value.get("value").unwrap_or(&Value::Null);
            slot.hub.import_har(document);
        }
        "ws_send" => ws_send_op(slot, value)?,
        "revoke_mobile_device" => {
            let id = value
                .get("device_id")
                .or_else(|| value.get("value").and_then(|v| v.get("device_id")))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| json_text(value));
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(Box::new(json_reply(
                    400,
                    "Bad Request",
                    &json!({"error": "need device_id"}),
                )));
            }
            let _ = slot.hub.mobile_sync().revoke_device(trimmed);
        }
        _ => {
            return Err(Box::new(json_reply(
                400,
                "Bad Request",
                &json!({"error": "unknown op"}),
            )));
        }
    }
    Ok(())
}

fn ws_send_op(slot: &Slot, value: &Value) -> std::result::Result<(), Box<Reply>> {
    let bad = |msg: &str| Box::new(json_reply(400, "Bad Request", &json!({ "error": msg })));
    let id = value
        .get("id")
        .or_else(|| value.get("flow_id"))
        .and_then(Value::as_u64)
        .ok_or_else(|| bad("need id"))?;
    let direction = match value
        .get("direction")
        .or_else(|| value.get("dir"))
        .and_then(Value::as_str)
    {
        None => crate::session::Direction::Request,
        Some(raw) => crate::ws::parse_direction(raw).ok_or_else(|| bad("invalid direction"))?,
    };
    let opcode = match value.get("opcode") {
        None | Some(Value::Null) => crate::ws::OP_TEXT,
        Some(Value::String(raw)) => {
            crate::ws::parse_opcode(raw).ok_or_else(|| bad("invalid opcode"))?
        }
        Some(Value::Number(num)) => num
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| bad("invalid opcode"))?,
        Some(_) => return Err(bad("invalid opcode")),
    };
    let raw_text = value
        .get("data")
        .or_else(|| value.get("payload"))
        .or_else(|| value.get("text"))
        .and_then(Value::as_str);
    let payload = if let Some(hex_raw) = value.get("hex").and_then(Value::as_str) {
        crate::ws::decode_hex(hex_raw).map_err(|err| bad(&err.to_string()))?
    } else if value.get("is_hex").and_then(Value::as_bool) == Some(true) {
        crate::ws::decode_hex(raw_text.unwrap_or("")).map_err(|err| bad(&err.to_string()))?
    } else if let Some(b64_raw) = value.get("payload_b64").and_then(Value::as_str) {
        session::base64_decode(b64_raw).ok_or_else(|| bad("invalid payload_b64"))?
    } else {
        raw_text.unwrap_or("").as_bytes().to_vec()
    };
    slot.hub
        .inject_ws_frame(id, direction, opcode, payload)
        .map_err(|err| bad(&err.to_string()))
}

fn sync_hub_op(slot: &mut Slot, op: &str, value: &Value) -> Reply {
    let mut save_error = None;
    let mut mock_meta: Option<(String, String)> = None;
    let mut pair_meta: Option<crate::mobile_sync::PairingPayload> = None;

    if let Some(res) = apply_config_hub_op(slot, op, value, &mut save_error) {
        if let Err(reply) = res {
            return *reply;
        }
    } else if let Some(res) = apply_profile_and_toggle_op(slot, op, value, &mut save_error) {
        if let Err(reply) = res {
            return *reply;
        }
    } else if op == "save_inline_mock" {
        match save_inline_mock_op(slot, value, &mut save_error) {
            Ok(meta) => mock_meta = Some(meta),
            Err(reply) => return *reply,
        }
    } else if op == "begin_mobile_pairing" {
        let ttl_secs = value
            .get("ttl_secs")
            .or_else(|| value.get("value").and_then(|v| v.get("ttl_secs")))
            .and_then(Value::as_u64);
        let ctx = web_pair_ctx(slot);
        pair_meta = Some(crate::web_mobile_sync::begin_pairing_payload(
            &ctx, None, ttl_secs,
        ));
    } else if let Err(reply) = apply_session_hub_op(slot, op, value) {
        return *reply;
    }

    if matches!(
        op,
        "set_rule_groups"
            | "set_timeouts"
            | "set_max_body_mb"
            | "set_relay_accept"
            | "set_relay_token"
            | "set_relay_url"
            | "set_update_mirror"
            | "activate_license"
            | "deactivate_license"
            | "set_filter"
            | "set_active_profile"
            | "select_profile"
            | "delete_profile"
            | "sync_profiles"
            | "set_watch_rules"
            | "set_redact"
            | "save_inline_mock"
            | "begin_mobile_pairing"
            | "revoke_mobile_device"
    ) {
        slot.hub.touch();
    }
    if matches!(
        op,
        "set_bypass"
            | "set_rules"
            | "set_rule_groups"
            | "set_upstream"
            | "set_timeouts"
            | "set_max_body_mb"
            | "set_proxy_auth"
            | "set_allow_hosts"
            | "set_ssl_keylog_path"
            | "set_relay_token"
            | "set_relay_url"
            | "set_update_mirror"
            | "activate_license"
            | "deactivate_license"
            | "set_filter"
            | "set_active_profile"
            | "select_profile"
            | "delete_profile"
            | "sync_profiles"
            | "set_watch_rules"
            | "set_redact"
            | "set_rules_enabled"
            | "set_breaks_enabled"
            | "set_show_tunnel_failures"
            | "set_relay_accept"
            | "reset_broken_config"
            | "save_inline_mock"
    ) {
        slot.prefs_rev = slot.prefs_rev.wrapping_add(1);
    }
    let mut body = state_value(slot);
    if let Some((mock_path, rules)) = mock_meta
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert("mock_path".to_string(), json!(mock_path));
        obj.insert("rules".to_string(), json!(rules));
    }
    if let Some(payload) = pair_meta
        && let Some(obj) = body.as_object_mut()
    {
        let uri = payload.to_uri();
        obj.insert("pairing".to_string(), json!(payload));
        obj.insert("pair_uri".to_string(), json!(uri));
    }
    if let Some(err) = save_error
        && let Some(obj) = body.as_object_mut()
    {
        obj.insert(
            "warning".to_string(),
            json!(format!("Failed to persist config to disk: {err}")),
        );
        obj.insert("save_error".to_string(), json!(err));
    }
    json_reply(200, "OK", &body)
}

fn begin_share_op(slot: &mut Slot, head: &Head, value: &Value) -> Reply {
    if slot.capture.is_none() {
        return json_reply(409, "Conflict", &json!({"error": "需要先开始抓包"}));
    }
    let minutes = value
        .get("minutes")
        .and_then(Value::as_u64)
        .unwrap_or(15)
        .clamp(1, 480);
    let filter = value.get("filter").and_then(Value::as_str).unwrap_or("");
    let strict = value
        .get("redact_strict")
        .and_then(Value::as_bool)
        .unwrap_or(slot.prefs.redact_strict);
    let redact = crate::share::RedactOptions::new(
        value
            .get("redact")
            .and_then(Value::as_bool)
            .unwrap_or(slot.prefs.redact_export),
        value
            .get("redact_fields")
            .and_then(Value::as_str)
            .unwrap_or(&slot.prefs.redact_fields),
    )
    .with_strict(strict);
    let relay_url = value.get("relay_url").and_then(Value::as_str).unwrap_or("");
    let relay_token = value
        .get("relay_token")
        .and_then(Value::as_str)
        .unwrap_or("");
    let port = slot
        .capture
        .as_ref()
        .map(|capture| capture.addr.port())
        .unwrap_or(slot.capture_port);
    let host = share_host(header(head, "host").unwrap_or(""));
    let local_base = format!("http://{host}:{port}");
    let local_only = !slot.capture_ip.is_unspecified();
    let route = match crate::relay::share_route(relay_url, relay_token, &local_base, local_only) {
        Ok(route) => route,
        Err(crate::relay::ShareRouteError::BadUrl) => {
            return json_reply(400, "Bad Request", &json!({"error": "中继地址无效"}));
        }
        Err(crate::relay::ShareRouteError::EmptyToken) => {
            return json_reply(400, "Bad Request", &json!({"error": "中继需要口令"}));
        }
    };
    if let Some(handle) = slot.relay_push.take() {
        handle.stop();
    }
    let (id, _expires) = slot.hub.begin_share_with_redact(
        Duration::from_secs(minutes.saturating_mul(60)),
        filter,
        redact,
    );
    let is_relay = matches!(&route, crate::relay::ShareRoute::Relay(_));
    let url = match route {
        crate::relay::ShareRoute::Local { base, .. } => format!("{base}/s/{id}"),
        crate::relay::ShareRoute::Relay(base) => {
            let url = base.share_url(&id);
            let handle = crate::relay::spawn_push(
                Arc::clone(&slot.hub),
                id.clone(),
                base,
                relay_token.trim().to_string(),
                |_| {},
            );
            crate::relay::remember_push(handle.clone());
            slot.relay_push = Some(handle);
            url
        }
    };
    json_reply(
        200,
        "OK",
        &json!({
            "ok": true,
            "id": id,
            "url": url,
            "relay": is_relay,
            "local_only": local_only && !is_relay,
        }),
    )
}

fn share_host(raw: &str) -> String {
    let host = if let Some(inner) = raw.strip_prefix('[') {
        inner.split(']').next().unwrap_or("")
    } else {
        raw.split(':').next().unwrap_or("")
    };
    if host.is_empty() || host == "0.0.0.0" {
        "127.0.0.1".to_string()
    } else {
        host.to_string()
    }
}

async fn replay_dispatch(hub: Arc<Hub>, op: &str, value: &Value) -> Reply {
    let (tx, rx) = tokio::sync::oneshot::channel();
    match op {
        "replay" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            let edit = override_from(value);
            hub.replay_later(id, edit, move |result| {
                let _ = tx.send(match result {
                    Ok(id) => json!({"id": id}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        "replay_batch" => {
            let Some(id) = json_id(value) else {
                return json_reply(400, "Bad Request", &json!({"error": "need id"}));
            };
            let count = json_u32(value, "count", 1);
            let concurrency = json_u32(value, "concurrency", 1);
            let interval_ms = value
                .get("interval_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let edit = override_from(value);
            hub.replay_batch_later(id, count, concurrency, interval_ms, edit, move |result| {
                let _ = tx.send(match result {
                    Ok(ids) => json!({"ids": ids}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        "send_composed" => {
            let edit = override_from(value);
            hub.send_composed_later(edit, move |result| {
                let _ = tx.send(match result {
                    Ok(id) => json!({"id": id}),
                    Err(err) => json!({"error": err.to_string()}),
                });
            });
        }
        _ => return json_reply(400, "Bad Request", &json!({"error": "unknown op"})),
    }
    match tokio::time::timeout(Duration::from_secs(30), rx).await {
        Ok(Ok(value)) => json_reply(200, "OK", &value),
        _ => json_reply(200, "OK", &json!({"error": "重放超时"})),
    }
}

pub(super) fn override_from(value: &Value) -> ReplayOverride {
    ReplayOverride {
        method: value
            .get("method")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        url: value
            .get("url")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string),
        headers: json_headers(value.get("headers")),
        body: json_body(value),
    }
}

fn json_body(value: &Value) -> Option<Vec<u8>> {
    if let Some(b64) = value.get("body_b64").and_then(Value::as_str)
        && let Some(bytes) = session::base64_decode(b64)
    {
        return Some(bytes);
    }
    value
        .get("body")
        .and_then(Value::as_str)
        .map(|text| text.as_bytes().to_vec())
}

fn json_text(value: &Value) -> String {
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn json_flag(value: &Value) -> Option<bool> {
    value.get("on").and_then(Value::as_bool)
}

fn parse_hub_color_arg(
    value: &Value,
) -> std::result::Result<Option<session::FlowColor>, Box<Reply>> {
    let raw = match value.get("color").or_else(|| value.get("value")) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) => s.trim(),
        Some(_) => {
            return Err(Box::new(json_reply(
                400,
                "Bad Request",
                &json!({"error": "invalid color"}),
            )));
        }
    };
    if raw.is_empty()
        || raw.eq_ignore_ascii_case("clear")
        || raw.eq_ignore_ascii_case("none")
        || matches!(raw, "清除" | "无")
    {
        return Ok(None);
    }
    session::FlowColor::parse(raw).map(Some).ok_or_else(|| {
        Box::new(json_reply(
            400,
            "Bad Request",
            &json!({"error": "invalid color"}),
        ))
    })
}

fn json_id(value: &Value) -> Option<u64> {
    value.get("id").and_then(Value::as_u64)
}

fn json_u32(value: &Value, key: &str, default: u32) -> u32 {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
        .unwrap_or(default)
}

fn json_headers(value: Option<&Value>) -> Option<Vec<(String, String)>> {
    let items = value?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| {
                let pair = item.as_array()?;
                Some((
                    pair.first()?.as_str()?.to_string(),
                    pair.get(1)?.as_str()?.to_string(),
                ))
            })
            .collect(),
    )
}
