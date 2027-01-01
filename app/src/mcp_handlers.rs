#[allow(unused_imports)]
use super::*;

pub(super) fn tool_list_flows(hub: &Hub, args: &Value) -> Value {
    let filter = args.get("filter").and_then(Value::as_str).unwrap_or("");
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let (matched, _) = hub.matching_ids(filter);
    let total_matched = matched.len();
    let start = total_matched.saturating_sub(limit);
    let newest_ids: Vec<u64> = matched[start..].iter().rev().map(|(id, _)| *id).collect();
    let items = summarize_flows_window(hub, &newest_ids);
    tool_json(&json!({
        "filter": filter,
        "count": items.len(),
        "total_matched": total_matched,
        "flows": items,
    }))
}

pub(super) fn tool_get_flow_detail(hub: &Hub, args: &Value) -> Value {
    let Some(id) = args.get("id").and_then(Value::as_u64) else {
        return tool_error("Missing required integer parameter `id`.");
    };
    let Some(flow) = hub.with_session(|session| session.hydrated(id)) else {
        return tool_error(format!("Flow #{id} not found in session."));
    };
    let tb = present::flow_timing_breakdown(&flow);
    let graphql_op = present::graphql_operation_label(&flow.path, &flow.request_body);
    let req_ct = present::content_type(&flow.request_headers);
    let res_ct = present::content_type(&flow.response_headers);
    let req_body = crate::mcp_tools::format_body_preview(
        &flow.request_body,
        flow.request_truncated,
        flow.request_expired(),
        req_ct,
    );
    let res_body = crate::mcp_tools::format_body_preview(
        &flow.response_body,
        flow.response_truncated,
        flow.response_expired(),
        res_ct,
    );
    let messages: Vec<Value> = if !flow.messages.is_empty() {
        flow.messages
            .iter()
            .map(|m| {
                json!({
                    "direction": match m.direction {
                        crate::session::Direction::Request => "send",
                        crate::session::Direction::Response => "receive",
                    },
                    "kind": m.kind,
                    "text": m.text,
                })
            })
            .collect()
    } else if zniff_core::grpc::is_grpc_flow(&flow) {
        let specs = hub.proto_specs_for_flow(&flow);
        let decoded = zniff_core::grpc::decode_grpc_messages_with_proto(&flow, &specs);
        decoded
            .messages
            .into_iter()
            .map(|m| {
                json!({
                    "direction": match m.direction {
                        crate::session::Direction::Request => "send",
                        crate::session::Direction::Response => "receive",
                    },
                    "kind": m.label,
                    "text": m.text,
                    "hint": m.hint,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let grpc_status = zniff_core::grpc::grpc_status(&flow);
    let grpc_status_name = grpc_status.and_then(zniff_core::grpc::grpc_status_name);
    let grpc_message = zniff_core::grpc::grpc_message(&flow);
    tool_json(&json!({
        "id": flow.id,
        "protocol": flow.protocol.label(),
        "method": flow.method,
        "url": flow.url,
        "host": flow.host,
        "path": flow.path,
        "client_ip": flow.client_ip,
        "status": flow.status,
        "error": flow.error.as_deref().map(mcp_localize_error),
        "grpc_status": grpc_status,
        "grpc_status_name": grpc_status_name,
        "grpc_message": grpc_message,
        "elapsed_ms": flow.elapsed_ms(),
        "request_bytes": flow.req_bytes(),
        "response_bytes": flow.res_bytes(),
        "request_expired": flow.request_expired(),
        "response_expired": flow.response_expired(),
        "graphql_op": graphql_op,
        "rule_hit": flow.rule_hit,
        "rule_hits": flow
            .rule_hits
            .iter()
            .map(|hit| {
                json!({
                    "group": hit.group_name,
                    "line": hit.line_no,
                    "verb": hit.verb,
                })
            })
            .collect::<Vec<_>>(),
        "comment": flow.comment,
        "pinned": flow.pinned,
        "color": flow.color(),
        "timing": {
            "dns_ms": tb.dns_ms,
            "tcp_ms": tb.tcp_ms,
            "tls_ms": tb.tls_ms,
            "wait_ms": tb.wait_ms,
            "download_ms": tb.download_ms,
            "total_ms": tb.total_ms,
            "reused": tb.reused,
            "server_addr": tb.server_addr,
            "tls_version": tb.tls_version,
            "client_cert": if tb.client_cert.is_empty() { Value::Null } else { Value::String(tb.client_cert) },
        },
        "request_headers": flow.request_headers,
        "request_body": req_body,
        "response_headers": flow.response_headers,
        "response_trailers": flow.response_trailers(),
        "response_body": res_body,
        "messages": messages,
    }))
}

pub(super) fn tool_get_session_summary(hub: &Hub, args: &Value) -> Value {
    let filter = args.get("filter").and_then(Value::as_str).unwrap_or("");
    // Plan under the Session lock and run any spilled-body pread outside the lock.
    let (matched, _) = hub.matching_ids(filter);
    let (session_total, memory_bytes, dropped, stats, facets) = hub.with_session(|session| {
        let flows: Vec<&crate::session::Flow> = matched
            .iter()
            .filter_map(|(id, _)| session.get(*id))
            .collect();
        let stats = FilteredStats::from_flows(flows.iter().copied());
        let facets = SessionFacets::from_flows(flows.iter().copied());
        (
            session.len(),
            session.memory_bytes(),
            session.dropped(),
            stats,
            facets,
        )
    });
    let slowest_flow = stats.max_elapsed.map(|(id, elapsed_ms, target)| {
        json!({
            "id": id,
            "elapsed_ms": elapsed_ms,
            "target": target,
        })
    });
    let domains: Vec<Value> = facets
        .domains
        .into_iter()
        .map(|entry| {
            json!({
                "label": entry.label,
                "token": entry.token,
                "count": entry.count,
                "error_count": entry.error_count,
            })
        })
        .collect();
    let apps: Vec<Value> = facets
        .apps
        .into_iter()
        .map(|entry| {
            json!({
                "label": entry.label,
                "token": entry.token,
                "count": entry.count,
                "error_count": entry.error_count,
            })
        })
        .collect();
    let allow_denied = hub.allow_denied_summary();
    let mut payload = json!({
        "filter": filter,
        "session_total": session_total,
        "matched_count": stats.total_count,
        "memory_bytes": memory_bytes,
        "dropped": dropped,
        "stats": {
            "total_count": stats.total_count,
            "s2xx": stats.s2xx,
            "s3xx": stats.s3xx,
            "s4xx": stats.s4xx,
            "s5xx": stats.s5xx,
            "failed": stats.failed,
            "pending": stats.pending,
            "total_req_bytes": stats.total_req_bytes,
            "total_res_bytes": stats.total_res_bytes,
            "total_bytes": stats.total_bytes,
            "avg_elapsed_ms": stats.avg_elapsed_ms,
            "slowest_flow": slowest_flow,
        },
        "facets": {
            "domains": domains,
            "apps": apps,
        },
    });
    if allow_denied.total > 0
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("allow_denied_total".to_string(), json!(allow_denied.total));
        let hosts: Vec<Value> = allow_denied
            .hosts
            .into_iter()
            .map(|(host, count)| json!({"host": host, "count": count}))
            .collect();
        obj.insert("allow_denied_hosts".to_string(), json!(hosts));
    }
    tool_json(&payload)
}

pub(super) fn tool_annotate_flow(hub: &Hub, args: &Value) -> Value {
    let Some(id) = args.get("id").and_then(Value::as_u64) else {
        return tool_error("Missing required integer parameter `id`.");
    };
    let comment_arg = args.get("comment").and_then(Value::as_str);
    let pinned_arg = args.get("pinned").and_then(Value::as_bool);
    let color_arg = match args.get("color") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("clear")
                || trimmed.eq_ignore_ascii_case("none")
                || matches!(trimmed, "清除" | "无")
            {
                Some(None)
            } else if let Some(c) = crate::session::FlowColor::parse(trimmed) {
                Some(Some(c))
            } else {
                return tool_error(format!(
                    "Invalid `color`: {raw:?}. Expected red, orange, yellow, green, blue, purple, or \"\" / \"clear\"."
                ));
            }
        }
        Some(_) => {
            return tool_error("`color` must be a string.");
        }
    };
    if comment_arg.is_none() && pinned_arg.is_none() && color_arg.is_none() {
        return tool_error("Provide at least one of `comment`, `pinned`, or `color`.");
    }
    if hub.with_session(|session| session.get(id).is_none()) {
        return tool_error(format!("Flow #{id} not found in session."));
    }
    if let Some(want_pinned) = pinned_arg
        && !hub.set_pinned(id, want_pinned)
    {
        return tool_error(format!(
            "Cannot pin flow #{id}: maximum pinned flows limit ({}) reached or flow disappeared.",
            crate::session::PIN_CAP
        ));
    }
    if let Some(note) = comment_arg
        && !hub.set_comment(id, note)
    {
        return tool_error(format!("Flow #{id} not found in session."));
    }
    if let Some(next_color) = color_arg
        && !hub.set_color(id, next_color)
    {
        return tool_error(format!("Flow #{id} not found in session."));
    }
    let Some((comment, pinned, color)) = hub.with_session(|session| {
        session
            .get(id)
            .map(|f| (f.comment.clone(), f.pinned, f.color().map(str::to_string)))
    }) else {
        return tool_error(format!("Flow #{id} not found in session."));
    };
    tool_json(&json!({
        "ok": true,
        "id": id,
        "comment": comment,
        "pinned": pinned,
        "color": color,
    }))
}

pub(super) async fn tool_replay_flow(hub: Arc<Hub>, args: &Value) -> Value {
    let id = args.get("id").and_then(Value::as_u64);
    let source = match id {
        Some(flow_id) => {
            let Some(found) = hub.with_session(|session| session.hydrated(flow_id)) else {
                return tool_error(format!("Flow #{flow_id} not found."));
            };
            Some(found)
        }
        None => None,
    };
    let method = args
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    let url = args.get("url").and_then(Value::as_str).map(str::to_string);
    let headers = args.get("headers").and_then(parse_headers_arg);
    let body = args
        .get("body")
        .and_then(Value::as_str)
        .map(|s| s.as_bytes().to_vec());

    let edit = ReplayOverride {
        method,
        url,
        headers,
        body,
    };
    match replay_once(Arc::clone(&hub), source, edit).await {
        Ok(new_id) => tool_get_flow_detail(&hub, &json!({ "id": new_id })),
        Err(err) => tool_error(format!("Replay failed: {err:#}")),
    }
}

pub(super) fn tool_get_rules(hub: &Hub) -> Value {
    tool_json(&json!({
        "rules": hub.rules_text(),
        "rule_groups": hub.rule_groups(),
        "effective_rules_count": hub.effective_rules_count(),
        "bypass": hub.bypass_text(),
        "apply_rules": hub.rules_enabled(),
        "apply_breaks": hub.breaks_enabled(),
    }))
}

fn parse_mcp_rule_groups(args: &Value) -> Result<Option<Vec<crate::config::RuleGroup>>, Value> {
    let Some(raw) = args.get("rule_groups") else {
        return Ok(None);
    };
    let Ok(parsed) = serde_json::from_value::<Vec<crate::config::RuleGroup>>(raw.clone()) else {
        return Err(tool_error(
            "`rule_groups` must be an array of {name, enabled?, rules?}.",
        ));
    };
    let clean = crate::config::sanitize_rule_groups(parsed);
    for group in &clean {
        let bad = rules::invalid_rule_lines(&group.rules);
        if !bad.is_empty() {
            let lines = bad
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(tool_error(format!(
                "Invalid rule syntax in group `{}` on line(s): {lines}",
                group.name
            )));
        }
    }
    Ok(Some(clean))
}

pub(super) fn tool_set_rules(hub: &Hub, args: &Value) -> Value {
    let new_rules = args.get("rules").and_then(Value::as_str);
    let rules_enabled = args.get("rules_enabled").and_then(Value::as_bool);
    let breaks_enabled = args.get("breaks_enabled").and_then(Value::as_bool);
    let parsed_groups = match parse_mcp_rule_groups(args) {
        Ok(groups) => groups,
        Err(err_reply) => return err_reply,
    };
    if new_rules.is_none()
        && parsed_groups.is_none()
        && rules_enabled.is_none()
        && breaks_enabled.is_none()
    {
        return tool_error(
            "Provide `rules`, `rule_groups`, and/or at least one switch (`rules_enabled`, `breaks_enabled`).",
        );
    }
    let append = args.get("append").and_then(Value::as_bool).unwrap_or(false);
    let combined = if let Some(new_rules) = new_rules {
        let next = if append {
            let existing = hub.rules_text();
            if existing.trim().is_empty() {
                new_rules.trim().to_string()
            } else {
                format!("{}\n{}", existing.trim_end(), new_rules.trim())
            }
        } else {
            new_rules.to_string()
        };
        let bad_lines = rules::invalid_rule_lines(&next);
        if !bad_lines.is_empty() {
            return tool_error(format!(
                "Invalid rule syntax on line(s): {}",
                bad_lines
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        Some(next)
    } else {
        None
    };

    if let Some(ref text) = combined {
        hub.set_rules(text);
    }
    if let Some(ref groups) = parsed_groups {
        hub.set_rule_groups(groups);
    }
    if let Some(enabled) = rules_enabled {
        hub.set_rules_enabled(enabled);
    }
    if let Some(enabled) = breaks_enabled {
        hub.set_breaks_enabled(enabled);
    }

    let save_res =
        crate::config::update_mode(hub.ca.dir(), crate::config::is_dev_mode(), |config| {
            if let Some(ref text) = combined {
                config.rules = text.clone();
            }
            if let Some(ref groups) = parsed_groups {
                config.rule_groups = groups.clone();
            }
            if let Some(enabled) = rules_enabled {
                config.rules_enabled = enabled;
            }
            if let Some(enabled) = breaks_enabled {
                config.breaks_enabled = enabled;
            }
        });
    let current_rules = hub.rules_text();
    let parsed_count = rules::parse_rules(&current_rules).len();
    let mut resp = json!({
        "ok": true,
        "active_rule_count": parsed_count,
        "effective_rules_count": hub.effective_rules_count(),
        "rules": current_rules,
        "rule_groups": hub.rule_groups(),
        "apply_rules": hub.rules_enabled(),
        "apply_breaks": hub.breaks_enabled(),
    });
    if let Err(err) = save_res {
        resp["warning"] = json!(format!("Failed to persist rules to disk: {err}"));
    }
    tool_json(&resp)
}

fn break_side_label(side: BreakSide) -> &'static str {
    match side {
        BreakSide::Request => "request",
        BreakSide::Response => "response",
    }
}

pub(super) fn tool_clear_flows(hub: &Hub, args: &Value) -> Value {
    let keep_pinned = args
        .get("keep_pinned")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let cleared = if keep_pinned {
        hub.clear_unpinned()
    } else {
        let total = hub.with_session(|s| s.len());
        hub.clear_session();
        total
    };
    let remaining = hub.with_session(|s| s.len());
    tool_json(&json!({
        "ok": true,
        "keep_pinned": keep_pinned,
        "cleared": cleared,
        "remaining": remaining,
    }))
}

pub(super) fn tool_manage_breaks(hub: &Hub, args: &Value) -> Value {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return tool_error(
            "Missing required `action` (`list`, `continue`, `continue_all`, `drop`).",
        );
    };
    match action {
        "list" => {
            let queue = hub.paused_queue();
            let items: Vec<Value> = hub.with_session(|session| {
                queue
                    .iter()
                    .map(|&(id, side)| {
                        let flow = session.get(id);
                        json!({
                            "id": id,
                            "side": break_side_label(side),
                            "method": flow.map(|f| f.method.as_str()).unwrap_or(""),
                            "url": flow.map(|f| f.url.as_str()).unwrap_or(""),
                            "status": flow.and_then(|f| f.status),
                        })
                    })
                    .collect()
            });
            tool_json(&json!({
                "paused_count": items.len(),
                "queue": items,
            }))
        }
        "continue_all" => {
            let released = hub.resolve_all_breaks();
            tool_json(&json!({
                "ok": true,
                "action": action,
                "released": released,
                "remaining": hub.paused_queue_len(),
            }))
        }
        "continue" | "drop" => {
            if args
                .get("id")
                .is_some_and(|v| !v.is_null() && v.as_u64().is_none())
            {
                return tool_error("`id` must be a non-negative integer flow ID.");
            }
            if let Some(id) = args.get("id").and_then(Value::as_u64)
                && hub.paused().map(|(hid, _)| hid) != Some(id)
                && !hub.promote_break(id)
            {
                return tool_error(format!(
                    "Flow #{id} is not currently paused at a breakpoint."
                ));
            }
            let Some((head_id, side)) = hub.paused() else {
                return tool_error("No flow is currently paused at a breakpoint.");
            };
            let status = if action == "continue" {
                match args.get("status") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let Some(code) = v.as_u64().and_then(|n| u16::try_from(n).ok()) else {
                            return tool_error("`status` must be an integer between 100 and 599.");
                        };
                        if !(100..=599).contains(&code) {
                            return tool_error("`status` must be an integer between 100 and 599.");
                        }
                        Some(code)
                    }
                }
            } else {
                None
            };
            let headers = match args.get("headers") {
                None | Some(Value::Null) => None,
                Some(v) => match parse_headers_arg(v) {
                    Some(parsed) => Some(parsed),
                    None => {
                        return tool_error(
                            "`headers` must be a `Name: Value` multiline string or string-valued JSON object.",
                        );
                    }
                },
            };
            let body = if action == "continue" {
                args.get("body")
                    .and_then(Value::as_str)
                    .map(|s| s.as_bytes().to_vec())
            } else {
                None
            };
            let ok = hub.resolve_break(BreakDecision {
                drop: action == "drop",
                headers: if action == "continue" { headers } else { None },
                body,
                status,
            });
            tool_json(&json!({
                "ok": ok,
                "id": head_id,
                "side": break_side_label(side),
                "action": action,
                "remaining": hub.paused_queue_len(),
            }))
        }
        other => tool_error(format!(
            "Unsupported `action`: {other}. Expected one of: list, continue, continue_all, drop."
        )),
    }
}

pub(super) fn tool_generate_openapi(hub: &Hub, args: &Value) -> Value {
    let filter = args.get("filter").and_then(Value::as_str).unwrap_or("");
    let redact_on = args.get("redact").and_then(Value::as_bool).unwrap_or(false);
    let want_yaml = args
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(|s| s.eq_ignore_ascii_case("yaml"));
    let (matched, _) = hub.matching_ids(filter);
    let flows = hub.with_session(|session| {
        matched
            .into_iter()
            .filter_map(|(id, _)| session.hydrated(id))
            .collect::<Vec<_>>()
    });
    let redact = crate::redact::RedactOptions {
        enabled: redact_on,
        ..Default::default()
    };
    let spec = crate::openapi::build_openapi_value(&flows, &redact);
    let (paths, operations) = crate::openapi::count_openapi_operations(&spec);
    if want_yaml {
        let yaml = crate::openapi::json_value_to_yaml(&spec);
        tool_json(&json!({
            "paths": paths,
            "operations": operations,
            "format": "yaml",
            "yaml": yaml,
            "spec": spec,
        }))
    } else {
        tool_json(&json!({
            "paths": paths,
            "operations": operations,
            "spec": spec,
        }))
    }
}
