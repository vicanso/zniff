#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone)]
pub(super) struct PlainHttpOpts {
    pub(super) initial_scheme: &'static str,
    pub(super) dial_override: Option<(String, u16)>,
    pub(super) force_close_client: bool,
}

impl Default for PlainHttpOpts {
    fn default() -> Self {
        Self {
            initial_scheme: "http",
            dial_override: None,
            force_close_client: false,
        }
    }
}

pub(super) struct PlainHttpReq {
    pub(super) method: String,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) path: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) opts: PlainHttpOpts,
}

pub(super) trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + ?Sized> AsyncStream for T {}

pub(super) async fn plain_http<S>(client: &mut S, head: &Head, hub: Arc<Hub>) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    plain_http_with_default_port(client, head, 80, hub).await
}

pub(super) async fn plain_http_with_default_port<S>(
    client: &mut S,
    head: &Head,
    default_port: u16,
    hub: Arc<Hub>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let (method, host, port, path) = request_target_with_default_port(head, default_port)?;
    if !hub.host_allowed(&host) {
        hub.record_allow_denied(&host);
        return write_host_not_allowed(client, &host, method.eq_ignore_ascii_case("HEAD")).await;
    }
    let client: Prefixed<&mut dyn AsyncStream> = Prefixed {
        prefix: Vec::new(),
        pos: 0,
        inner: client,
    };
    let has_proxy_auth = head
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"));
    let open_headers = if has_proxy_auth {
        head.headers
            .iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("proxy-authorization"))
            .cloned()
            .collect()
    } else {
        head.headers.clone()
    };
    let req_headers = if has_proxy_auth {
        Some(open_headers.clone())
    } else {
        None
    };
    let id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: method.clone(),
        host: host.clone(),
        path: path.clone(),
        url: format!("http://{}{path}", display_authority(&host, port, "http")),
        request_headers: open_headers,
    });
    let res = plain_http_inner_cow(
        client,
        head,
        Arc::clone(&hub),
        id,
        PlainHttpReq {
            method,
            host,
            port,
            path,
            headers: Vec::new(),
            opts: PlainHttpOpts::default(),
        },
        req_headers,
    )
    .await;
    if let Err(ref err) = res {
        let _ = hub.set_error_if_unset(id, &explain_flow_error(err));
    }
    res
}

pub(super) async fn plain_http_inner(
    client: Prefixed<&mut dyn AsyncStream>,
    head: &Head,
    hub: Arc<Hub>,
    id: u64,
    mut req: PlainHttpReq,
) -> Result<()> {
    let headers = std::mem::take(&mut req.headers);
    plain_http_inner_cow(client, head, hub, id, req, Some(headers)).await
}

async fn plain_http_inner_cow(
    mut client: Prefixed<&mut dyn AsyncStream>,
    head: &Head,
    hub: Arc<Hub>,
    id: u64,
    req: PlainHttpReq,
    mut headers_owned: Option<Vec<(String, String)>>,
) -> Result<()> {
    let mut method = req.method;
    let mut host = req.host;
    let mut port = req.port;
    let mut path = req.path;
    let mut scheme = req.opts.initial_scheme;
    let mut dial_override = req.opts.dial_override;
    let force_close_client = req.opts.force_close_client;
    let mut body_override: Option<Vec<u8>> = None;
    let mut request_taken = false;
    let mut request_recorded = false;
    let mut request_overflowed = false;
    let mut break_overrode_body = false;
    let mut strip_request_encoding = false;
    let has_expect = header_has_expect_100_continue(&head.headers);
    let websocket = header_is_websocket(headers_owned.as_deref().unwrap_or(&head.headers));
    let flow_now_ms = crate::rule_vars::VarContext::current_ms();
    let req_encoding_header = header_value(&head.headers, "content-encoding");
    let mut plan = if websocket {
        hub.note_resolve_hit(id, &host);
        rules::Effect::default()
    } else {
        let has_op_rules = hub.has_op_rules();
        let mut ops = if has_op_rules {
            crate::present::graphql_operations(&path, &[])
        } else {
            Vec::new()
        };
        let req_has_body =
            content_length(&head.headers).is_some_and(|l| l > 0) || is_chunked(&head.headers);
        let mut decoded_for_match: Option<Vec<u8>> = None;
        if !has_expect && hub.needs_request_body_buffer(&host, &path) {
            let req_cap = hub.request_buffer_cap();
            if let Some(len) = content_length(&head.headers) {
                if len <= req_cap && len > 0 {
                    let raw = read_exact(&mut client, len).await?;
                    request_taken = true;
                    let decoded = note_decoded(
                        &hub,
                        id,
                        Direction::Request,
                        &raw,
                        req_encoding_header.as_deref(),
                    );
                    request_recorded = true;
                    if has_op_rules {
                        ops = crate::present::graphql_operations(&path, &decoded);
                    }
                    decoded_for_match = Some(decoded);
                    body_override = Some(raw);
                } else if len > req_cap {
                    request_overflowed = true;
                }
            } else if is_chunked(&head.headers) {
                match read_chunked_limited(&mut client, req_cap).await? {
                    LimitedRead::Whole(raw) => {
                        request_taken = true;
                        let decoded = note_decoded(
                            &hub,
                            id,
                            Direction::Request,
                            &raw,
                            req_encoding_header.as_deref(),
                        );
                        request_recorded = true;
                        if has_op_rules {
                            ops = crate::present::graphql_operations(&path, &decoded);
                        }
                        decoded_for_match = Some(decoded);
                        body_override = Some(raw);
                    }
                    LimitedRead::Overflow { wire_prefix } => {
                        client.rewind(wire_prefix);
                        request_overflowed = true;
                    }
                }
            }
        }
        let match_body = if request_overflowed {
            if hub.has_req_body_break(&host, &path) {
                hub.append_comment(id, "[break skipped: body > 1MB]");
            } else if hub.has_req_body_cond(&host, &path) {
                hub.append_comment(id, "[rule skipped: body > 1MB]");
            }
            None
        } else if let Some(ref dec) = decoded_for_match {
            Some(dec.as_slice())
        } else if !req_has_body {
            Some(&[][..])
        } else {
            None
        };
        if hub.has_active_rules() {
            let match_headers = headers_owned.as_deref().unwrap_or(&head.headers);
            let req_ctx = rules::ReqMatchCtx {
                host: &host,
                path: &path,
                headers: match_headers,
                body: match_body,
                ops: &ops,
            };
            hub.note_rules_with_req(id, &req_ctx);
            hub.plan_with_req(&req_ctx)
        } else {
            rules::Effect::default()
        }
    };
    if !plan.delay.is_zero() {
        tokio::time::sleep(plan.delay).await;
    }
    if !plan.request_headers.is_empty() {
        let headers = headers_owned.get_or_insert_with(|| head.headers.clone());
        let init_body = current_decoded_request_body(
            &hub,
            id,
            body_override.as_deref(),
            break_overrode_body || strip_request_encoding,
            req_encoding_header.as_deref(),
        );
        let expanded = expand_header_ops_for_flow(
            &plan.request_headers,
            &crate::rule_vars::VarContext {
                method: &method,
                host: &host,
                target: &path,
                headers,
                body: &init_body,
                status: None,
                now_ms: flow_now_ms,
            },
            false,
        );
        rules::apply_header_ops(headers, &expanded);
        hub.replace_request_headers(id, headers.clone());
    }
    let cors = plan.cors;
    let throttle_up_bps = plan.throttle_up_bps;
    let throttle_down_bps = plan.throttle_down_bps;
    let mut break_response: Option<rules::BreakCondition> = None;
    if cors && method.eq_ignore_ascii_case("OPTIONS") && plan.action.is_none() {
        if !request_taken {
            let _ = drain_request(
                &mut client,
                headers_owned.as_deref().unwrap_or(&head.headers),
                &hub,
                id,
            )
            .await;
        }
        let mut resp_headers = Vec::new();
        rules::ensure_cors(&mut resp_headers);
        let expanded_res = expand_header_ops_for_flow(
            &plan.response_headers,
            &crate::rule_vars::VarContext {
                method: &method,
                host: &host,
                target: &path,
                headers: &resp_headers,
                body: &[],
                status: Some(204),
                now_ms: flow_now_ms,
            },
            false,
        );
        rules::apply_header_ops(&mut resp_headers, &expanded_res);
        if !plan.response_delay.is_zero() {
            tokio::time::sleep(plan.response_delay).await;
        }
        write_static(&mut client, &hub, id, 204, "No Content", &resp_headers, &[]).await?;
        return Ok(());
    }
    match plan.action.take() {
        Some(Action::MapLocal {
            path_prefix,
            file,
            status,
            fallback,
        }) => match rules::resolve_map_local_target(file.as_deref(), &path_prefix, &path) {
            Ok(resolved) => {
                if !request_taken {
                    let _ = drain_request(
                        &mut client,
                        headers_owned.as_deref().unwrap_or(&head.headers),
                        &hub,
                        id,
                    )
                    .await;
                }
                let expanded_res = expand_header_ops_for_flow(
                    &plan.response_headers,
                    &crate::rule_vars::VarContext {
                        method: &method,
                        host: &host,
                        target: &path,
                        headers: &[],
                        body: &[],
                        status: Some(status),
                        now_ms: flow_now_ms,
                    },
                    false,
                );
                if !plan.response_delay.is_zero() {
                    tokio::time::sleep(plan.response_delay).await;
                }
                return write_mapped_file(
                    &mut client,
                    &hub,
                    id,
                    resolved.as_deref(),
                    status,
                    &expanded_res,
                    cors,
                    throttle_down_bps,
                )
                .await;
            }
            Err(rules::MapLocalError::NotFound(_)) if fallback => {
                hub.append_comment(id, "map-local(fallback)");
            }
            Err(err) => {
                if !request_taken {
                    let _ = drain_request(
                        &mut client,
                        headers_owned.as_deref().unwrap_or(&head.headers),
                        &hub,
                        id,
                    )
                    .await;
                }
                let body = err.message();
                hub.set_error(id, body.clone());
                if !plan.response_delay.is_zero() {
                    tokio::time::sleep(plan.response_delay).await;
                }
                write_static(
                    &mut client,
                    &hub,
                    id,
                    502,
                    "Bad Gateway",
                    &[("Content-Type".into(), "text/plain".into())],
                    body.as_bytes(),
                )
                .await?;
                return Ok(());
            }
        },
        Some(Action::BreakRequest(_)) => {
            let decision = hub.wait_break(id, BreakSide::Request).await;
            if decision.drop {
                if !request_taken && !has_expect {
                    let _ = drain_request(
                        &mut client,
                        headers_owned.as_deref().unwrap_or(&head.headers),
                        &hub,
                        id,
                    )
                    .await;
                }
                hub.set_error(id, "断点丢弃");
                hub.mark_finished(id);
                let _ = client.shutdown().await;
                return Ok(());
            }
            if let Some(next) = decision.headers {
                hub.replace_request_headers(id, next.clone());
                headers_owned = Some(next);
            }
            if let Some(b) = decision.body {
                body_override = Some(b);
                break_overrode_body = true;
                strip_request_encoding = true;
            }
        }
        Some(Action::MapRemote { url, path_prefix }) => {
            if let Some((next_scheme, next_host, next_port, next_path)) = parse_http_url(&url) {
                if !hub.host_allowed(&next_host) {
                    hub.record_allow_denied(&next_host);
                    if !request_taken {
                        let _ = drain_request(
                            &mut client,
                            headers_owned.as_deref().unwrap_or(&head.headers),
                            &hub,
                            id,
                        )
                        .await;
                    }
                    hub.set_error(id, format!("目标域名未在允许列表中: {next_host}"));
                    hub.mark_finished(id);
                    return write_host_not_allowed(
                        &mut client,
                        &next_host,
                        method.eq_ignore_ascii_case("HEAD"),
                    )
                    .await;
                }
                scheme = if next_scheme == "https" {
                    "https"
                } else {
                    "http"
                };
                host = next_host;
                port = next_port;
                dial_override = None;
                path = rules::map_remote_path(&next_path, &path_prefix, &path);
                let authority = display_authority(&host, port, scheme);
                hub.retarget(
                    id,
                    host.clone(),
                    path.clone(),
                    format!("{scheme}://{authority}{path}"),
                );
                let headers = headers_owned.get_or_insert_with(|| head.headers.clone());
                if let Some(pos) = headers
                    .iter()
                    .position(|(k, _)| k.eq_ignore_ascii_case("host"))
                {
                    headers[pos].1 = authority.clone();
                } else {
                    headers.push(("Host".to_string(), authority.clone()));
                }
                hub.replace_request_headers(id, headers.clone());
            }
        }
        Some(Action::BreakResponse(cond)) => break_response = Some(cond),
        None => {}
        Some(Action::Block { drop_conn, status }) => {
            if !request_taken {
                let _ = drain_request(
                    &mut client,
                    headers_owned.as_deref().unwrap_or(&head.headers),
                    &hub,
                    id,
                )
                .await;
            }
            if drop_conn {
                hub.set_error(id, "规则阻断 (连接已断开)");
                hub.mark_finished(id);
                let _ = client.shutdown().await;
                return Ok(());
            }
            let mut resp_headers = vec![("Content-Length".to_string(), "0".to_string())];
            if cors {
                rules::ensure_cors(&mut resp_headers);
            }
            let expanded_res = expand_header_ops_for_flow(
                &plan.response_headers,
                &crate::rule_vars::VarContext {
                    method: &method,
                    host: &host,
                    target: &path,
                    headers: &resp_headers,
                    body: &[],
                    status: Some(status),
                    now_ms: flow_now_ms,
                },
                false,
            );
            rules::apply_header_ops(&mut resp_headers, &expanded_res);
            if !plan.response_delay.is_zero() {
                tokio::time::sleep(plan.response_delay).await;
            }
            write_static(
                &mut client,
                &hub,
                id,
                status,
                reason_phrase(status),
                &resp_headers,
                &[],
            )
            .await?;
            return Ok(());
        }
    }
    if !plan.query_ops.is_empty() {
        let cur_body = current_decoded_request_body(
            &hub,
            id,
            body_override.as_deref(),
            break_overrode_body || strip_request_encoding,
            req_encoding_header.as_deref(),
        );
        let ctx = crate::rule_vars::VarContext {
            method: &method,
            host: &host,
            target: &path,
            headers: headers_owned.as_deref().unwrap_or(&head.headers),
            body: &cur_body,
            status: None,
            now_ms: flow_now_ms,
        };
        let expanded_query = crate::rule_vars::expand_query_ops(&plan.query_ops, &ctx);
        if let Some(next) = rules::apply_query_ops(&path, &expanded_query) {
            path = next;
            hub.retarget(
                id,
                host.clone(),
                path.clone(),
                format!(
                    "{scheme}://{}{path}",
                    display_authority(&host, port, scheme)
                ),
            );
        }
    }
    if !plan.request_replaces.is_empty() {
        let cur_body = current_decoded_request_body(
            &hub,
            id,
            body_override.as_deref(),
            break_overrode_body || strip_request_encoding,
            req_encoding_header.as_deref(),
        );
        let ctx = crate::rule_vars::VarContext {
            method: &method,
            host: &host,
            target: &path,
            headers: headers_owned.as_deref().unwrap_or(&head.headers),
            body: &cur_body,
            status: None,
            now_ms: flow_now_ms,
        };
        let expanded_replaces = crate::rule_vars::expand_replaces(&plan.request_replaces, &ctx);
        if let Some(next) = rules::replace_target(&path, &expanded_replaces) {
            path = next;
            hub.retarget(
                id,
                host.clone(),
                path.clone(),
                format!(
                    "{scheme}://{}{path}",
                    display_authority(&host, port, scheme)
                ),
            );
        }
    }
    if !break_overrode_body
        && !hub.is_memory_pressure_active()
        && (!plan.request_replaces.is_empty() || !plan.request_json_ops.is_empty())
    {
        let req_cap = hub.request_buffer_cap();
        if has_expect && body_override.is_none() {
            if !plan.request_json_ops.is_empty() {
                hub.append_comment(
                    id,
                    "[json rule skipped: request body withheld by Expect: 100-continue]",
                );
            }
        } else if request_overflowed {
            hub.append_comment(id, "[rule skipped: body > 1MB]");
        } else if let Some(raw) = body_override.take() {
            if !raw.is_empty() {
                let encoding = header_value(&head.headers, "content-encoding");
                if let Some(next) = rewrite_body(
                    &hub,
                    id,
                    &raw,
                    encoding.as_deref(),
                    &plan.request_replaces,
                    &plan.request_json_ops,
                    Some((
                        &method,
                        &host,
                        &path,
                        headers_owned.as_deref().unwrap_or(&head.headers),
                        None,
                        flow_now_ms,
                    )),
                ) {
                    strip_request_encoding = true;
                    body_override = Some(next);
                } else {
                    body_override = Some(raw);
                }
            } else {
                body_override = Some(raw);
            }
        } else if let Some(len) = content_length(&head.headers) {
            if len > req_cap {
                hub.append_comment(id, "[rule skipped: body > 1MB]");
            } else if len > 0 {
                request_taken = true;
                let raw = read_exact(&mut client, len).await?;
                let encoding = header_value(&head.headers, "content-encoding");
                if let Some(next) = rewrite_body(
                    &hub,
                    id,
                    &raw,
                    encoding.as_deref(),
                    &plan.request_replaces,
                    &plan.request_json_ops,
                    Some((
                        &method,
                        &host,
                        &path,
                        headers_owned.as_deref().unwrap_or(&head.headers),
                        None,
                        flow_now_ms,
                    )),
                ) {
                    strip_request_encoding = true;
                    body_override = Some(next);
                } else {
                    note_decoded(&hub, id, Direction::Request, &raw, encoding.as_deref());
                    request_recorded = true;
                    body_override = Some(raw);
                }
            }
        } else if is_chunked(&head.headers) {
            match read_chunked_limited(&mut client, req_cap).await? {
                LimitedRead::Whole(raw) => {
                    request_taken = true;
                    let encoding = header_value(&head.headers, "content-encoding");
                    if !raw.is_empty()
                        && let Some(next) = rewrite_body(
                            &hub,
                            id,
                            &raw,
                            encoding.as_deref(),
                            &plan.request_replaces,
                            &plan.request_json_ops,
                            Some((
                                &method,
                                &host,
                                &path,
                                headers_owned.as_deref().unwrap_or(&head.headers),
                                None,
                                flow_now_ms,
                            )),
                        )
                    {
                        strip_request_encoding = true;
                        body_override = Some(next);
                    } else {
                        if !raw.is_empty() {
                            note_decoded(&hub, id, Direction::Request, &raw, encoding.as_deref());
                        }
                        request_recorded = true;
                        body_override = Some(raw);
                    }
                }
                LimitedRead::Overflow { wire_prefix } => {
                    client.rewind(wire_prefix);
                    hub.append_comment(id, "[rule skipped: body > 1MB]");
                }
            }
        }
    }
    if !break_overrode_body
        && !request_overflowed
        && !websocket
        && !hub.is_memory_pressure_active()
        && (plan.hooks.iter().any(|h| h.phase.runs_request())
            || hub.has_request_interceptors(&host, &path))
    {
        let authority = display_authority(&host, port, scheme);
        let cur_body = current_decoded_request_body(
            &hub,
            id,
            body_override.as_deref(),
            break_overrode_body || strip_request_encoding,
            req_encoding_header.as_deref(),
        );
        if let Some(outcome) = hub
            .run_request_hooks(RequestHookInput {
                flow_id: id,
                specs: &plan.hooks,
                method: &method,
                scheme,
                host: &host,
                authority: &authority,
                path: &path,
                headers: headers_owned.as_deref().unwrap_or(&head.headers),
                body: &cur_body,
            })
            .await
        {
            match outcome {
                RequestHookOutcome::RespondWith(resp) => {
                    if !request_taken {
                        let _ = drain_request(
                            &mut client,
                            headers_owned.as_deref().unwrap_or(&head.headers),
                            &hub,
                            id,
                        )
                        .await;
                    }
                    let mut resp_headers = resp.headers;
                    let expanded_res = expand_header_ops_for_flow(
                        &plan.response_headers,
                        &crate::rule_vars::VarContext {
                            method: &method,
                            host: &host,
                            target: &path,
                            headers: &resp_headers,
                            body: &resp.body,
                            status: Some(resp.status),
                            now_ms: flow_now_ms,
                        },
                        false,
                    );
                    rules::apply_header_ops(&mut resp_headers, &expanded_res);
                    if cors {
                        rules::ensure_cors(&mut resp_headers);
                    }
                    resp_headers.retain(|(name, _)| {
                        !name.eq_ignore_ascii_case("transfer-encoding")
                            && !name.eq_ignore_ascii_case("content-length")
                    });
                    if !plan.response_delay.is_zero() {
                        tokio::time::sleep(plan.response_delay).await;
                    }
                    write_static_throttled(
                        &mut client,
                        &hub,
                        id,
                        resp.status,
                        reason_phrase(resp.status),
                        &resp_headers,
                        &resp.body,
                        throttle_down_bps,
                    )
                    .await?;
                    return Ok(());
                }
                RequestHookOutcome::Mutate(hook_mut) => {
                    if let Some(next_method) = hook_mut.method {
                        method = next_method;
                        hub.set_method(id, method.clone());
                    }
                    if let Some(next_path) = hook_mut.path {
                        path = next_path;
                        hub.retarget(
                            id,
                            host.clone(),
                            path.clone(),
                            format!("{scheme}://{authority}{path}"),
                        );
                    }
                    if let Some(next_headers) = hook_mut.headers {
                        headers_owned = Some(next_headers);
                    }
                    if let Some(next_body) = hook_mut.body {
                        body_override = Some(next_body);
                        strip_request_encoding = true;
                    }
                    let synced_body = current_decoded_request_body(
                        &hub,
                        id,
                        body_override.as_deref(),
                        strip_request_encoding,
                        req_encoding_header.as_deref(),
                    );
                    hub.replace_request(
                        id,
                        headers_owned.as_deref().unwrap_or(&head.headers).to_vec(),
                        synced_body,
                    );
                }
            }
        }
    }
    if crate::rule_vars::header_ops_use_req_context(&plan.request_headers) {
        let headers = headers_owned.get_or_insert_with(|| head.headers.clone());
        let signed_body = current_decoded_request_body(
            &hub,
            id,
            body_override.as_deref(),
            break_overrode_body || strip_request_encoding,
            req_encoding_header.as_deref(),
        );
        let expanded = expand_header_ops_for_flow(
            &plan.request_headers,
            &crate::rule_vars::VarContext {
                method: &method,
                host: &host,
                target: &path,
                headers,
                body: &signed_body,
                status: None,
                now_ms: flow_now_ms,
            },
            true,
        );
        if !expanded.is_empty() {
            rules::apply_header_ops(headers, &expanded);
            if body_override.is_some()
                && (strip_request_encoding || break_overrode_body || !request_recorded)
            {
                hub.replace_request(
                    id,
                    headers.clone(),
                    body_override.clone().unwrap_or_default(),
                );
            } else {
                hub.replace_request_headers(id, headers.clone());
            }
        }
    }
    if scheme == "https" {
        let body = if let Some(body) = body_override {
            let headers = headers_owned.get_or_insert_with(|| head.headers.clone());
            headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("transfer-encoding")
                    && !(strip_request_encoding && name.eq_ignore_ascii_case("content-encoding"))
                    && !name.eq_ignore_ascii_case("content-length")
            });
            headers.push(("Content-Length".into(), body.len().to_string()));
            if strip_request_encoding || break_overrode_body || !request_recorded {
                hub.replace_request(id, headers.clone(), body.clone());
            }
            if !request_taken {
                let _ = discard_request(&mut client, &head.headers).await;
            }
            body
        } else if !request_taken {
            read_client_request_body(&mut client, &head.headers, has_expect, &hub, id).await?
        } else {
            Vec::new()
        };
        return exchange_tls(
            &mut client,
            &hub,
            id,
            TlsExchangeTarget {
                method: &method,
                host: &host,
                port,
                path: &path,
                headers: headers_owned.as_deref().unwrap_or(&head.headers),
                body: &body,
            },
            TlsExchangeOpts {
                dial_override: dial_override.as_ref().map(|(h, p)| (h.as_str(), *p)),
                force_close_client,
                plan: &plan,
                break_response: break_response.as_ref(),
                throttle_up_bps,
                throttle_down_bps,
                flow_now_ms,
            },
        )
        .await;
    }
    let (dial_host, dial_port) = dial_override
        .as_ref()
        .map(|(h, p)| (h.as_str(), *p))
        .unwrap_or((host.as_str(), port));
    let pool_key = pool_key(dial_host, dial_port, &hub);
    let (mut origin, mut conn_info) = match hub.take_idle(pool_key.clone()).await {
        Some(stream) => {
            let server_addr = stream
                .peer_addr()
                .map(|a| a.to_string())
                .unwrap_or_default();
            (
                stream,
                crate::session::ConnInfo {
                    reused: true,
                    server_addr,
                    ..Default::default()
                },
            )
        }
        None => match timeout(
            hub.connect_timeout(),
            dial_timed(dial_host, dial_port, &hub, false),
        )
        .await
        {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(err.context("连接源站")),
            Err(_) => return Err(anyhow!("连接源站超时")),
        },
    };
    origin.set_nodelay(true).ok();
    if let Some(body) = &body_override {
        let headers = headers_owned.get_or_insert_with(|| head.headers.clone());
        headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("transfer-encoding")
                && !(strip_request_encoding && name.eq_ignore_ascii_case("content-encoding"))
                && !name.eq_ignore_ascii_case("content-length")
        });
        headers.push(("Content-Length".into(), body.len().to_string()));
    }
    let upstream = hub.upstream_for_host(dial_host);
    let via_http_upstream = upstream.as_ref().is_some_and(Upstream::is_http_proxy);
    let target = if via_http_upstream {
        format!(
            "http://{}{path}",
            display_authority(dial_host, dial_port, "http")
        )
    } else {
        path.clone()
    };
    let mut outbound = format!("{method} {target} HTTP/1.1\r\n");
    let mut has_host = false;
    let mut has_connection = false;
    let mut connection_close = false;
    for (name, value) in headers_owned.as_deref().unwrap_or(&head.headers) {
        if name.eq_ignore_ascii_case("proxy-connection")
            || name.eq_ignore_ascii_case("proxy-authorization")
            || name.eq_ignore_ascii_case("proxy-authenticate")
            || (body_override.is_some()
                && (name.eq_ignore_ascii_case("content-length")
                    || name.eq_ignore_ascii_case("transfer-encoding")))
            || (strip_request_encoding && name.eq_ignore_ascii_case("content-encoding"))
            || (websocket && name.eq_ignore_ascii_case("sec-websocket-extensions"))
        {
            continue;
        }
        if name.eq_ignore_ascii_case("host") {
            has_host = true;
        }
        if name.eq_ignore_ascii_case("connection") {
            has_connection = true;
            connection_close = value.eq_ignore_ascii_case("close");
        }
        outbound.push_str(name);
        outbound.push_str(": ");
        outbound.push_str(value);
        outbound.push_str("\r\n");
    }
    if !has_host {
        outbound.push_str(&format!(
            "Host: {}\r\n",
            display_authority(&host, port, "http")
        ));
    }
    if via_http_upstream
        && let Some(auth) = upstream.as_ref().and_then(|u| u.auth_header.as_deref())
    {
        outbound.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    if !has_connection {
        outbound.push_str("Connection: keep-alive\r\n");
    }
    if let Some(body) = &body_override {
        outbound.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    outbound.push_str("\r\n");
    if origin.write_all(outbound.as_bytes()).await.is_err() {
        let (next_origin, next_info) = match timeout(
            hub.connect_timeout(),
            dial_timed(dial_host, dial_port, &hub, false),
        )
        .await
        {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(err.context("连接源站")),
            Err(_) => return Err(anyhow!("连接源站超时")),
        };
        origin = next_origin;
        conn_info = next_info;
        origin.set_nodelay(true).ok();
        origin.write_all(outbound.as_bytes()).await?;
    }
    hub.set_conn_info(id, conn_info);
    let encoding = header_value(
        headers_owned.as_deref().unwrap_or(&head.headers),
        "content-encoding",
    );
    let mut request_body_copied = false;
    if let Some(body) = &body_override {
        write_all_throttled(&mut origin, body, throttle_up_bps).await?;
        if strip_request_encoding || break_overrode_body || !request_recorded {
            hub.replace_request(
                id,
                headers_owned.as_deref().unwrap_or(&head.headers).to_vec(),
                body.clone(),
            );
        }
        if !request_taken {
            let _ = discard_request(&mut client, &head.headers).await;
        }
    } else if !has_expect {
        copy_message_body(
            &mut client,
            &mut origin,
            &head.headers,
            &hub,
            id,
            Direction::Request,
            encoding.clone(),
            throttle_up_bps,
            false,
        )
        .await?;
        request_body_copied = true;
    }
    let resp_timeout = hub.response_header_timeout();
    let (mut resp_bytes, mut resp_rest) = read_header_block_with_timeout(&mut origin, resp_timeout)
        .await
        .context("读取源站响应")?;
    let mut resp = parse_head(&resp_bytes)?;
    let (mut status, mut reason) = status_and_reason(&resp.start);
    let mut interim_count = 0;
    while (100..=199).contains(&status) && status != 101 {
        interim_count += 1;
        if interim_count > 16 {
            anyhow::bail!("过多 1xx 中间响应");
        }
        client.write_all(&resp_bytes).await?;
        if has_expect && status == 100 && !request_body_copied && body_override.is_none() {
            copy_message_body(
                &mut client,
                &mut origin,
                &head.headers,
                &hub,
                id,
                Direction::Request,
                encoding.clone(),
                throttle_up_bps,
                false,
            )
            .await?;
            request_body_copied = true;
        }
        let (next_bytes, next_rest) =
            read_header_block_prefixed_with_timeout(&mut origin, resp_rest, resp_timeout).await?;
        resp_bytes = next_bytes;
        resp_rest = next_rest;
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    if websocket {
        resp_bytes = strip_ws_extension(&resp_bytes);
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    let mut resp_headers = resp.headers.clone();
    if !websocket {
        let expanded_res = expand_header_ops_for_flow(
            &plan.response_headers,
            &crate::rule_vars::VarContext {
                method: &method,
                host: &host,
                target: &path,
                headers: &resp_headers,
                body: &[],
                status: Some(status),
                now_ms: flow_now_ms,
            },
            false,
        );
        rules::apply_header_ops(&mut resp_headers, &expanded_res);
        if cors {
            rules::ensure_cors(&mut resp_headers);
        }
    }
    hub.set_response(id, status, resp_headers.clone(), None);
    let ws_upgrade =
        status == 101 && header_is_websocket(headers_owned.as_deref().unwrap_or(&head.headers));
    if ws_upgrade {
        hub.mark_protocol(id, Protocol::WebSocket);
    }
    if websocket {
        client.write_all(&resp_bytes).await?;
    }
    if ws_upgrade {
        let copied = copy_with_messages(&mut client, &mut origin, &hub, id, &resp_rest).await;
        hub.mark_finished(id);
        copied?;
        return Ok(());
    }
    if !plan.response_delay.is_zero() && !websocket {
        tokio::time::sleep(plan.response_delay).await;
    }
    let has_resp_hooks = !websocket
        && (plan.hooks.iter().any(|h| h.phase.runs_response())
            || hub.has_response_interceptors(&host, &path));
    let no_resp_body = response_has_no_body(&method, status);
    let mut origin = Prefixed {
        prefix: resp_rest,
        pos: 0,
        inner: origin,
    };
    let resp_cap = hub.limits().body_cap;
    if !websocket
        && break_response.is_none()
        && !hub.is_memory_pressure_active()
        && (has_resp_hooks
            || (!no_resp_body
                && (!plan.response_replaces.is_empty() || !plan.response_json_ops.is_empty())))
    {
        let buffered_resp = if no_resp_body {
            Some(Vec::new())
        } else if let Some(len) = content_length(&resp_headers) {
            if len > resp_cap {
                hub.append_comment(id, "[rule skipped: body > 1MB]");
                None
            } else {
                Some(read_exact(&mut origin, len).await?)
            }
        } else if is_chunked(&resp_headers) {
            match read_chunked_limited(&mut origin, resp_cap).await? {
                LimitedRead::Whole(raw) => Some(raw),
                LimitedRead::Overflow { wire_prefix } => {
                    origin.rewind(wire_prefix);
                    hub.append_comment(id, "[rule skipped: body > 1MB]");
                    None
                }
            }
        } else {
            match read_eof_limited(&mut origin, resp_cap).await? {
                LimitedRead::Whole(raw) => Some(raw),
                LimitedRead::Overflow { wire_prefix } => {
                    origin.rewind(wire_prefix);
                    hub.append_comment(id, "[rule skipped: body > 1MB]");
                    None
                }
            }
        };
        if let Some(raw) = buffered_resp {
            let encoding = header_value(&resp_headers, "content-encoding");
            let mut next_body = if !raw.is_empty() {
                rewrite_body(
                    &hub,
                    id,
                    &raw,
                    encoding.as_deref(),
                    &plan.response_replaces,
                    &plan.response_json_ops,
                    Some((
                        &method,
                        &host,
                        &path,
                        &resp_headers,
                        Some(status),
                        flow_now_ms,
                    )),
                )
            } else {
                None
            };
            if has_resp_hooks {
                let flow_url = format!(
                    "{scheme}://{}{path}",
                    display_authority(&host, port, scheme)
                );
                let (mutated_body, head_changed) = apply_response_hooks(
                    &hub,
                    id,
                    &plan.hooks,
                    &method,
                    &flow_url,
                    &raw,
                    encoding.as_deref(),
                    next_body,
                    &mut status,
                    &mut resp_headers,
                )
                .await;
                next_body = mutated_body;
                if head_changed {
                    reason = reason_phrase(status).to_string();
                }
            }
            if let Some(next) = next_body {
                resp_headers.retain(|(name, _)| {
                    !name.eq_ignore_ascii_case("content-encoding")
                        && !name.eq_ignore_ascii_case("transfer-encoding")
                        && !name.eq_ignore_ascii_case("content-length")
                });
                resp_headers.push(("Content-Length".into(), next.len().to_string()));
                hub.replace_response(id, status, resp_headers.clone(), next.clone());
                write_bytes(
                    &mut client,
                    status,
                    &reason,
                    &wire_response_headers(&resp_headers, status, force_close_client),
                    &next,
                    throttle_down_bps,
                )
                .await?;
                hub.mark_finished(id);
                return Ok(());
            }
            resp_headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("transfer-encoding")
                    && !name.eq_ignore_ascii_case("content-length")
            });
            resp_headers.push(("Content-Length".into(), raw.len().to_string()));
            hub.replace_response_head(id, status, resp_headers.clone());
            write_bytes(
                &mut client,
                status,
                &reason,
                &wire_response_headers(&resp_headers, status, force_close_client),
                &raw,
                throttle_down_bps,
            )
            .await?;
            note_decoded(&hub, id, Direction::Response, &raw, encoding.as_deref());
            hub.mark_finished(id);
            return Ok(());
        }
    }
    if let Some(ref cond) = break_response
        && cond.matches_headers(&resp_headers)
    {
        match read_capped_body(&mut origin, &resp_headers, resp_cap, no_resp_body).await {
            Ok(Some(body)) => {
                let encoding = header_value(&resp_headers, "content-encoding");
                let decoded = if !body.is_empty() {
                    note_decoded(&hub, id, Direction::Response, &body, encoding.as_deref())
                } else {
                    Vec::new()
                };
                let body_matched = if cond.needs_body() {
                    cond.matches_body(&decoded)
                } else {
                    true
                };
                if !body_matched {
                    write_bytes(
                        &mut client,
                        status,
                        reason_phrase(status),
                        &wire_response_headers(&resp_headers, status, force_close_client),
                        &body,
                        throttle_down_bps,
                    )
                    .await?;
                    hub.mark_finished(id);
                    return Ok(());
                }
                let decision = hub.wait_break(id, BreakSide::Response).await;
                if decision.drop {
                    hub.clear_response(id);
                    hub.set_error(id, "断点丢弃");
                    hub.mark_finished(id);
                    let _ = client.shutdown().await;
                    return Ok(());
                }
                let mut next_headers = decision.headers.unwrap_or(resp_headers);
                let replaced_body = decision.body.is_some();
                let next_body = decision.body.unwrap_or(body);
                if replaced_body {
                    next_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
                }
                if let Some(code) = decision.status {
                    status = code;
                }
                let reason = reason_phrase(status);
                if replaced_body {
                    hub.replace_response(id, status, next_headers.clone(), next_body.clone());
                } else {
                    hub.replace_response_head(id, status, next_headers.clone());
                }
                write_bytes(
                    &mut client,
                    status,
                    reason,
                    &wire_response_headers(&next_headers, status, force_close_client),
                    &next_body,
                    throttle_down_bps,
                )
                .await?;
                hub.mark_finished(id);
                return Ok(());
            }
            Ok(None) => {
                hub.set_error(id, "响应断点跳过，body 超过 1 MB");
            }
            Err(err) => {
                let text = format!("响应断点读 body 失败: {err}");
                hub.set_error(id, text.clone());
                write_static(
                    &mut client,
                    &hub,
                    id,
                    502,
                    "Bad Gateway",
                    &[("Content-Type".into(), "text/plain".into())],
                    text.as_bytes(),
                )
                .await?;
                return Ok(());
            }
        }
    }
    if !websocket {
        let head = render_response_head(
            status,
            &reason,
            &wire_response_headers(&resp_headers, status, force_close_client),
        );
        client.write_all(head.as_bytes()).await?;
    }
    let encoding = header_value(&resp_headers, "content-encoding");
    let reusable = copy_message_body(
        &mut origin,
        &mut client,
        &resp_headers,
        &hub,
        id,
        Direction::Response,
        encoding,
        throttle_down_bps,
        no_resp_body,
    )
    .await?;
    hub.mark_finished(id);
    let response_close = header_value(&resp.headers, "connection")
        .is_some_and(|value| value.eq_ignore_ascii_case("close"));
    let req_has_body =
        content_length(&head.headers).is_some_and(|l| l > 0) || is_chunked(&head.headers);
    let request_body_settled =
        !has_expect || !req_has_body || request_body_copied || body_override.is_some();
    if reusable
        && request_body_settled
        && !connection_close
        && !response_close
        && status != 101
        && let Some(stream) = origin.into_idle()
    {
        hub.park_idle(pool_key, stream).await;
    }
    Ok(())
}
