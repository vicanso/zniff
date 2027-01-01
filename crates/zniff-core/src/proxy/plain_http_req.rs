#[allow(unused_imports)]
use super::*;

async fn drain_if_untaken(client: &mut Prefixed<&mut dyn AsyncStream>, flow: &PlainHttpFlow<'_>) {
    if !flow.request_taken {
        let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
        let _ = drain_request(client, headers, &flow.hub, flow.id).await;
    }
}

async fn buffer_request_for_match(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
    has_op_rules: bool,
    ops: &mut Vec<String>,
) -> Result<Option<Vec<u8>>> {
    let upstream_needs_replay_buf =
        flow.hub
            .upstream_for(&flow.host, &flow.path)
            .is_some_and(|u| {
                u.is_http_proxy() && u.ntlm_creds.is_some() && u.kind != UpstreamKind::Ntlm
            });
    if flow.has_expect
        || (!flow.hub.needs_request_body_buffer(&flow.host, &flow.path)
            && !upstream_needs_replay_buf)
    {
        return Ok(None);
    }
    let req_cap = flow.hub.request_buffer_cap();
    if let Some(len) = content_length(&flow.head.headers) {
        if len <= req_cap && len > 0 {
            let raw = read_exact(client, len).await?;
            flow.request_taken = true;
            let decoded = note_decoded(
                &flow.hub,
                flow.id,
                Direction::Request,
                &raw,
                flow.req_encoding_header.as_deref(),
            );
            flow.request_recorded = true;
            if has_op_rules {
                *ops = crate::present::graphql_operations(&flow.path, &decoded);
            }
            flow.body_override = Some(raw);
            return Ok(Some(decoded));
        }
        if len > req_cap {
            flow.request_overflowed = true;
        }
        return Ok(None);
    }
    if is_chunked(&flow.head.headers) {
        match read_chunked_limited(client, req_cap).await? {
            LimitedRead::Whole { bytes: raw, .. } => {
                flow.request_taken = true;
                let decoded = note_decoded(
                    &flow.hub,
                    flow.id,
                    Direction::Request,
                    &raw,
                    flow.req_encoding_header.as_deref(),
                );
                flow.request_recorded = true;
                if has_op_rules {
                    *ops = crate::present::graphql_operations(&flow.path, &decoded);
                }
                flow.body_override = Some(raw);
                return Ok(Some(decoded));
            }
            LimitedRead::Overflow { wire_prefix } => {
                client.rewind(wire_prefix);
                flow.request_overflowed = true;
            }
        }
    }
    Ok(None)
}

pub(super) async fn prepare_plain_http_plan(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<()> {
    flow.plan = if flow.websocket {
        if flow.hub.resolve_for_host(&flow.host).is_some() {
            flow.hub.note_resolve_hit(flow.id, &flow.host);
        } else {
            flow.hub.note_upstream_hit(flow.id, &flow.host, &flow.path);
        }
        rules::Effect::default()
    } else {
        let has_op_rules = flow.hub.has_op_rules();
        let mut ops = if has_op_rules {
            crate::present::graphql_operations(&flow.path, &[])
        } else {
            Vec::new()
        };
        let req_has_body = content_length(&flow.head.headers).is_some_and(|l| l > 0)
            || is_chunked(&flow.head.headers);
        let decoded_for_match =
            buffer_request_for_match(client, flow, has_op_rules, &mut ops).await?;
        let match_body = if flow.request_overflowed {
            let cap = flow.hub.request_buffer_cap();
            if flow.hub.has_req_body_break(&flow.host, &flow.path) {
                flow.hub
                    .append_comment(flow.id, &break_skipped_body_note(cap));
            } else if flow.hub.has_req_body_cond(&flow.host, &flow.path) {
                flow.hub
                    .append_comment(flow.id, &rule_skipped_body_note(cap));
            }
            None
        } else if let Some(ref dec) = decoded_for_match {
            Some(dec.as_slice())
        } else if !req_has_body {
            Some(&[][..])
        } else {
            None
        };
        if flow.hub.has_active_rules() {
            let match_headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
            let req_ctx = rules::ReqMatchCtx {
                host: &flow.host,
                path: &flow.path,
                headers: match_headers,
                body: match_body,
                ops: &ops,
            };
            flow.resolved_upstream = flow.hub.upstream_for_req(&req_ctx);
            flow.hub.note_rules_with_req(flow.id, &req_ctx);
            flow.hub.plan_with_req(&req_ctx)
        } else {
            flow.resolved_upstream = flow.hub.upstream_for(&flow.host, &flow.path);
            rules::Effect::default()
        }
    };
    if !flow.plan.delay.is_zero() {
        tokio::time::sleep(flow.plan.delay).await;
    }
    if !flow.plan.request_headers.is_empty() {
        let init_body = flow.decoded_request_body();
        let headers = flow
            .headers_owned
            .get_or_insert_with(|| flow.head.headers.clone());
        let expanded = expand_header_ops_for_flow(
            &flow.plan.request_headers,
            &crate::rule_vars::VarContext {
                method: &flow.method,
                host: &flow.host,
                target: &flow.path,
                headers,
                body: &init_body,
                status: None,
                now_ms: flow.flow_now_ms,
            },
            false,
        );
        rules::apply_header_ops(headers, &expanded);
        flow.hub.replace_request_headers(flow.id, headers.clone());
    }
    Ok(())
}

async fn respond_options_cors(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &PlainHttpFlow<'_>,
) -> Result<()> {
    drain_if_untaken(client, flow).await;
    let mut resp_headers = Vec::new();
    rules::ensure_cors(&mut resp_headers);
    let expanded_res = expand_header_ops_for_flow(
        &flow.plan.response_headers,
        &crate::rule_vars::VarContext {
            method: &flow.method,
            host: &flow.host,
            target: &flow.path,
            headers: &resp_headers,
            body: &[],
            status: Some(204),
            now_ms: flow.flow_now_ms,
        },
        false,
    );
    rules::apply_header_ops(&mut resp_headers, &expanded_res);
    if !flow.plan.response_delay.is_zero() {
        tokio::time::sleep(flow.plan.response_delay).await;
    }
    write_static(
        client,
        &flow.hub,
        flow.id,
        204,
        "No Content",
        &resp_headers,
        &[],
    )
    .await
}

async fn handle_action_map_local(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &PlainHttpFlow<'_>,
    path_prefix: String,
    file: Option<std::path::PathBuf>,
    status: u16,
    fallback: bool,
) -> Result<StepOutcome> {
    match rules::resolve_map_local_target(file.as_deref(), &path_prefix, &flow.path) {
        Ok(resolved) => {
            drain_if_untaken(client, flow).await;
            let expanded_res = expand_header_ops_for_flow(
                &flow.plan.response_headers,
                &crate::rule_vars::VarContext {
                    method: &flow.method,
                    host: &flow.host,
                    target: &flow.path,
                    headers: &[],
                    body: &[],
                    status: Some(status),
                    now_ms: flow.flow_now_ms,
                },
                false,
            );
            if !flow.plan.response_delay.is_zero() {
                tokio::time::sleep(flow.plan.response_delay).await;
            }
            write_mapped_file(
                client,
                &flow.hub,
                flow.id,
                resolved.as_deref(),
                status,
                &expanded_res,
                flow.plan.cors,
                flow.plan.throttle_down_bps,
            )
            .await?;
            Ok(StepOutcome::Done)
        }
        Err(rules::MapLocalError::NotFound(_)) if fallback => {
            flow.hub.append_comment(flow.id, "map-local(fallback)");
            Ok(StepOutcome::Continue)
        }
        Err(err) => {
            drain_if_untaken(client, flow).await;
            let body = err.message();
            flow.hub.set_error(flow.id, body.clone());
            if !flow.plan.response_delay.is_zero() {
                tokio::time::sleep(flow.plan.response_delay).await;
            }
            write_static(
                client,
                &flow.hub,
                flow.id,
                502,
                "Bad Gateway",
                &[("Content-Type".into(), "text/plain".into())],
                body.as_bytes(),
            )
            .await?;
            Ok(StepOutcome::Done)
        }
    }
}

async fn handle_action_break_request(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<StepOutcome> {
    let decision = flow.hub.wait_break(flow.id, BreakSide::Request).await;
    if decision.drop {
        if !flow.request_taken && !flow.has_expect {
            let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
            let _ = drain_request(client, headers, &flow.hub, flow.id).await;
        }
        flow.hub.set_error(flow.id, "断点丢弃");
        flow.hub.mark_finished(flow.id);
        let _ = client.shutdown().await;
        return Ok(StepOutcome::Done);
    }
    if let Some(next) = decision.headers {
        flow.hub.replace_request_headers(flow.id, next.clone());
        flow.headers_owned = Some(next);
    }
    if let Some(b) = decision.body {
        flow.body_override = Some(b);
        flow.break_overrode_body = true;
        flow.strip_request_encoding = true;
    }
    Ok(StepOutcome::Continue)
}

async fn handle_action_map_remote(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
    url: String,
    path_prefix: String,
) -> Result<StepOutcome> {
    let Some((next_scheme, next_host, next_port, next_path)) = parse_http_url(&url) else {
        return Ok(StepOutcome::Continue);
    };
    if !flow.hub.host_allowed(&next_host) {
        flow.hub.record_allow_denied(&next_host);
        drain_if_untaken(client, flow).await;
        flow.hub
            .set_error(flow.id, format!("目标域名未在允许列表中: {next_host}"));
        flow.hub.mark_finished(flow.id);
        write_host_not_allowed(client, &next_host, flow.method.eq_ignore_ascii_case("HEAD"))
            .await?;
        return Ok(StepOutcome::Done);
    }
    flow.scheme = if next_scheme == "https" {
        "https"
    } else {
        "http"
    };
    flow.host = next_host;
    flow.port = next_port;
    flow.dial_override = None;
    flow.path = rules::map_remote_path(&next_path, &path_prefix, &flow.path);
    flow.retarget_flow();
    let authority = display_authority(&flow.host, flow.port, flow.scheme);
    let headers = flow
        .headers_owned
        .get_or_insert_with(|| flow.head.headers.clone());
    if let Some(pos) = headers
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case("host"))
    {
        headers[pos].1 = authority;
    } else {
        headers.push(("Host".to_string(), authority));
    }
    flow.hub.replace_request_headers(flow.id, headers.clone());
    Ok(StepOutcome::Continue)
}

async fn handle_action_block(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &PlainHttpFlow<'_>,
    drop_conn: bool,
    status: u16,
) -> Result<StepOutcome> {
    drain_if_untaken(client, flow).await;
    if drop_conn {
        flow.hub.set_error(flow.id, "规则阻断 (连接已断开)");
        flow.hub.mark_finished(flow.id);
        let _ = client.shutdown().await;
        return Ok(StepOutcome::Done);
    }
    let mut resp_headers = vec![("Content-Length".to_string(), "0".to_string())];
    if flow.plan.cors {
        rules::ensure_cors(&mut resp_headers);
    }
    let expanded_res = expand_header_ops_for_flow(
        &flow.plan.response_headers,
        &crate::rule_vars::VarContext {
            method: &flow.method,
            host: &flow.host,
            target: &flow.path,
            headers: &resp_headers,
            body: &[],
            status: Some(status),
            now_ms: flow.flow_now_ms,
        },
        false,
    );
    rules::apply_header_ops(&mut resp_headers, &expanded_res);
    if !flow.plan.response_delay.is_zero() {
        tokio::time::sleep(flow.plan.response_delay).await;
    }
    write_static(
        client,
        &flow.hub,
        flow.id,
        status,
        reason_phrase(status),
        &resp_headers,
        &[],
    )
    .await?;
    Ok(StepOutcome::Done)
}

pub(super) async fn handle_plain_http_action(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<StepOutcome> {
    if flow.plan.cors && flow.method.eq_ignore_ascii_case("OPTIONS") && flow.plan.action.is_none() {
        respond_options_cors(client, flow).await?;
        return Ok(StepOutcome::Done);
    }
    match flow.plan.action.take() {
        Some(Action::MapLocal {
            path_prefix,
            file,
            status,
            fallback,
        }) => handle_action_map_local(client, flow, path_prefix, file, status, fallback).await,
        Some(Action::ReplayHar { file, fallback, .. }) => {
            let mods = SyntheticResponseMods {
                method: &flow.method,
                host: &flow.host,
                path: &flow.path,
                flow_now_ms: flow.flow_now_ms,
                cors: flow.plan.cors,
                response_ops: &flow.plan.response_headers,
                response_replaces: &flow.plan.response_replaces,
                response_json_ops: &flow.plan.response_json_ops,
            };
            if let Some(resp) =
                resolve_har_replay_response(&flow.hub, flow.id, &file, fallback, &mods)
            {
                drain_if_untaken(client, flow).await;
                if !flow.plan.response_delay.is_zero() {
                    tokio::time::sleep(flow.plan.response_delay).await;
                }
                write_static_for_method(
                    client,
                    &flow.hub,
                    flow.id,
                    resp.status,
                    reason_phrase(resp.status),
                    &resp.headers,
                    &resp.body,
                    flow.plan.throttle_down_bps,
                    flow.method.eq_ignore_ascii_case("HEAD"),
                )
                .await?;
                return Ok(StepOutcome::Done);
            }
            Ok(StepOutcome::Continue)
        }
        Some(Action::BreakRequest(_)) => handle_action_break_request(client, flow).await,
        Some(Action::MapRemote { url, path_prefix }) => {
            handle_action_map_remote(client, flow, url, path_prefix).await
        }
        Some(Action::BreakResponse(cond)) => {
            flow.break_response = Some(cond);
            Ok(StepOutcome::Continue)
        }
        Some(Action::Block { drop_conn, status }) => {
            handle_action_block(client, flow, drop_conn, status).await
        }
        None => Ok(StepOutcome::Continue),
    }
}

fn try_rewrite_plain_req_bytes(
    flow: &PlainHttpFlow<'_>,
    raw: &[u8],
    encoding: Option<&str>,
) -> Option<Vec<u8>> {
    if raw.is_empty() {
        return None;
    }
    let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
    rewrite_body(
        &flow.hub,
        flow.id,
        raw,
        encoding,
        &flow.plan.request_replaces,
        &flow.plan.request_json_ops,
        Some((
            &flow.method,
            &flow.host,
            &flow.path,
            headers,
            None,
            flow.flow_now_ms,
        )),
    )
}

async fn rewrite_plain_request_body(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<()> {
    if flow.break_overrode_body
        || flow.hub.is_memory_pressure_active()
        || (flow.plan.request_replaces.is_empty() && flow.plan.request_json_ops.is_empty())
    {
        return Ok(());
    }
    let req_cap = flow.hub.request_buffer_cap();
    if flow.has_expect && flow.body_override.is_none() {
        if !flow.plan.request_json_ops.is_empty() {
            flow.hub.append_comment(
                flow.id,
                "[json rule skipped: request body withheld by Expect: 100-continue]",
            );
        }
        return Ok(());
    }
    if flow.request_overflowed {
        flow.hub
            .append_comment(flow.id, &rule_skipped_body_note(req_cap));
        return Ok(());
    }
    let encoding = header_value(&flow.head.headers, "content-encoding");
    if let Some(raw) = flow.body_override.take() {
        if let Some(next) = try_rewrite_plain_req_bytes(flow, &raw, encoding.as_deref()) {
            flow.strip_request_encoding = true;
            flow.body_override = Some(next);
        } else {
            flow.body_override = Some(raw);
        }
        return Ok(());
    }
    if let Some(len) = content_length(&flow.head.headers) {
        if len > req_cap {
            flow.hub
                .append_comment(flow.id, &rule_skipped_body_note(req_cap));
        } else if len > 0 {
            flow.request_taken = true;
            let raw = read_exact(client, len).await?;
            if let Some(next) = try_rewrite_plain_req_bytes(flow, &raw, encoding.as_deref()) {
                flow.strip_request_encoding = true;
                flow.body_override = Some(next);
            } else {
                note_decoded(
                    &flow.hub,
                    flow.id,
                    Direction::Request,
                    &raw,
                    encoding.as_deref(),
                );
                flow.request_recorded = true;
                flow.body_override = Some(raw);
            }
        }
        return Ok(());
    }
    if is_chunked(&flow.head.headers) {
        match read_chunked_limited(client, req_cap).await? {
            LimitedRead::Whole { bytes: raw, .. } => {
                flow.request_taken = true;
                if let Some(next) = try_rewrite_plain_req_bytes(flow, &raw, encoding.as_deref()) {
                    flow.strip_request_encoding = true;
                    flow.body_override = Some(next);
                } else {
                    if !raw.is_empty() {
                        note_decoded(
                            &flow.hub,
                            flow.id,
                            Direction::Request,
                            &raw,
                            encoding.as_deref(),
                        );
                    }
                    flow.request_recorded = true;
                    flow.body_override = Some(raw);
                }
            }
            LimitedRead::Overflow { wire_prefix } => {
                client.rewind(wire_prefix);
                flow.hub
                    .append_comment(flow.id, &rule_skipped_body_note(req_cap));
            }
        }
    }
    Ok(())
}

async fn run_plain_request_hooks(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<StepOutcome> {
    if flow.break_overrode_body
        || flow.request_overflowed
        || flow.websocket
        || flow.hub.is_memory_pressure_active()
        || (!flow.plan.hooks.iter().any(|h| h.phase.runs_request())
            && !flow.hub.has_request_interceptors(&flow.host, &flow.path))
    {
        return Ok(StepOutcome::Continue);
    }
    let authority = display_authority(&flow.host, flow.port, flow.scheme);
    let cur_body = flow.decoded_request_body();
    let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
    let Some(outcome) = flow
        .hub
        .run_request_hooks(RequestHookInput {
            flow_id: flow.id,
            specs: &flow.plan.hooks,
            method: &flow.method,
            scheme: flow.scheme,
            host: &flow.host,
            authority: &authority,
            path: &flow.path,
            headers,
            body: &cur_body,
        })
        .await
    else {
        return Ok(StepOutcome::Continue);
    };
    match outcome {
        RequestHookOutcome::RespondWith(resp) => {
            drain_if_untaken(client, flow).await;
            let mut resp_headers = resp.headers;
            let expanded_res = expand_header_ops_for_flow(
                &flow.plan.response_headers,
                &crate::rule_vars::VarContext {
                    method: &flow.method,
                    host: &flow.host,
                    target: &flow.path,
                    headers: &resp_headers,
                    body: &resp.body,
                    status: Some(resp.status),
                    now_ms: flow.flow_now_ms,
                },
                false,
            );
            rules::apply_header_ops(&mut resp_headers, &expanded_res);
            if flow.plan.cors {
                rules::ensure_cors(&mut resp_headers);
            }
            resp_headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("transfer-encoding")
                    && !name.eq_ignore_ascii_case("content-length")
            });
            if !flow.plan.response_delay.is_zero() {
                tokio::time::sleep(flow.plan.response_delay).await;
            }
            write_static_throttled(
                client,
                &flow.hub,
                flow.id,
                resp.status,
                reason_phrase(resp.status),
                &resp_headers,
                &resp.body,
                flow.plan.throttle_down_bps,
            )
            .await?;
            Ok(StepOutcome::Done)
        }
        RequestHookOutcome::Mutate(hook_mut) => {
            if let Some(next_method) = hook_mut.method {
                flow.method = next_method;
                flow.hub.set_method(flow.id, flow.method.clone());
            }
            if let Some(next_path) = hook_mut.path {
                flow.path = next_path;
                flow.retarget_flow();
            }
            if let Some(next_headers) = hook_mut.headers {
                flow.headers_owned = Some(next_headers);
            }
            if let Some(next_body) = hook_mut.body {
                flow.body_override = Some(next_body);
                flow.strip_request_encoding = true;
            }
            let synced_body = flow.decoded_request_body();
            let synced_headers = flow
                .headers_owned
                .as_deref()
                .unwrap_or(&flow.head.headers)
                .to_vec();
            flow.hub
                .replace_request(flow.id, synced_headers, synced_body);
            Ok(StepOutcome::Continue)
        }
    }
}

pub(super) async fn apply_plain_request_rewrites_and_hooks(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<StepOutcome> {
    if !flow.plan.query_ops.is_empty() {
        let cur_body = flow.decoded_request_body();
        let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
        let ctx = crate::rule_vars::VarContext {
            method: &flow.method,
            host: &flow.host,
            target: &flow.path,
            headers,
            body: &cur_body,
            status: None,
            now_ms: flow.flow_now_ms,
        };
        let expanded_query = crate::rule_vars::expand_query_ops(&flow.plan.query_ops, &ctx);
        if let Some(next) = rules::apply_query_ops(&flow.path, &expanded_query) {
            flow.path = next;
            flow.retarget_flow();
        }
    }
    if !flow.plan.request_replaces.is_empty() {
        let cur_body = flow.decoded_request_body();
        let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
        let ctx = crate::rule_vars::VarContext {
            method: &flow.method,
            host: &flow.host,
            target: &flow.path,
            headers,
            body: &cur_body,
            status: None,
            now_ms: flow.flow_now_ms,
        };
        let expanded_replaces =
            crate::rule_vars::expand_replaces(&flow.plan.request_replaces, &ctx);
        if let Some(next) = rules::replace_target(&flow.path, &expanded_replaces) {
            flow.path = next;
            flow.retarget_flow();
        }
    }
    rewrite_plain_request_body(client, flow).await?;
    if matches!(
        run_plain_request_hooks(client, flow).await?,
        StepOutcome::Done
    ) {
        return Ok(StepOutcome::Done);
    }
    if crate::rule_vars::header_ops_use_req_context(&flow.plan.request_headers) {
        let signed_body = flow.decoded_request_body();
        let headers = flow
            .headers_owned
            .get_or_insert_with(|| flow.head.headers.clone());
        let expanded = expand_header_ops_for_flow(
            &flow.plan.request_headers,
            &crate::rule_vars::VarContext {
                method: &flow.method,
                host: &flow.host,
                target: &flow.path,
                headers,
                body: &signed_body,
                status: None,
                now_ms: flow.flow_now_ms,
            },
            true,
        );
        if !expanded.is_empty() {
            rules::apply_header_ops(headers, &expanded);
            if flow.body_override.is_some()
                && (flow.strip_request_encoding
                    || flow.break_overrode_body
                    || !flow.request_recorded)
            {
                flow.hub.replace_request(
                    flow.id,
                    headers.clone(),
                    flow.body_override.clone().unwrap_or_default(),
                );
            } else {
                flow.hub.replace_request_headers(flow.id, headers.clone());
            }
        }
    }
    Ok(StepOutcome::Continue)
}
