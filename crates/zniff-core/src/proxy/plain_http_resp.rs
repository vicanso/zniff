#[allow(unused_imports)]
use super::*;

struct PlainRespHead {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    raw_conn_close: bool,
    ws_upgrade: bool,
    no_body: bool,
}

pub(super) async fn forward_plain_https(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<()> {
    let body = if let Some(body) = flow.body_override.take() {
        let strip = flow.strip_request_encoding;
        let headers = flow
            .headers_owned
            .get_or_insert_with(|| flow.head.headers.clone());
        headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("transfer-encoding")
                && !(strip && name.eq_ignore_ascii_case("content-encoding"))
                && !name.eq_ignore_ascii_case("content-length")
        });
        headers.push(("Content-Length".into(), body.len().to_string()));
        if strip || flow.break_overrode_body || !flow.request_recorded {
            flow.hub
                .replace_request(flow.id, headers.clone(), body.clone());
        }
        if !flow.request_taken {
            let _ = discard_request(client, &flow.head.headers).await;
        }
        body
    } else if !flow.request_taken {
        read_client_request_body(
            client,
            &flow.head.headers,
            flow.has_expect,
            &flow.hub,
            flow.id,
        )
        .await?
    } else {
        Vec::new()
    };
    let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
    exchange_tls(
        client,
        &flow.hub,
        flow.id,
        TlsExchangeTarget {
            method: &flow.method,
            host: &flow.host,
            port: flow.port,
            path: &flow.path,
            headers,
            body: &body,
        },
        TlsExchangeOpts {
            dial_override: flow.dial_override.as_ref().map(|(h, p)| (h.as_str(), *p)),
            force_close_client: flow.force_close_client,
            plan: &flow.plan,
            break_response: flow.break_response.as_ref(),
            throttle_up_bps: flow.plan.throttle_up_bps,
            throttle_down_bps: flow.plan.throttle_down_bps,
            flow_now_ms: flow.flow_now_ms,
        },
    )
    .await
}

async fn dial_origin_plain(
    dial_host: &str,
    dial_port: u16,
    hub: &Hub,
    upstream: Option<&Upstream>,
) -> Result<(OriginStream, crate::session::ConnInfo)> {
    match timeout(
        hub.connect_timeout(),
        dial_timed_with_upstream(dial_host, dial_port, hub, upstream, false),
    )
    .await
    {
        Ok(Ok(pair)) => Ok(pair),
        Ok(Err(err)) => Err(err.context("连接源站")),
        Err(_) => Err(anyhow!("连接源站超时")),
    }
}

async fn open_or_reuse_plain_origin(
    pool_key: &(String, u16),
    dial_host: &str,
    dial_port: u16,
    hub: &Hub,
    upstream: Option<&Upstream>,
) -> Result<(OriginStream, crate::session::ConnInfo)> {
    match hub.take_idle(pool_key.clone()).await {
        Some(stream) => {
            let server_addr = stream
                .peer_addr()
                .map(|a| a.to_string())
                .unwrap_or_default();
            Ok((
                OriginStream::Tcp(stream),
                crate::session::ConnInfo {
                    reused: true,
                    server_addr,
                    ..Default::default()
                },
            ))
        }
        None => dial_origin_plain(dial_host, dial_port, hub, upstream).await,
    }
}

struct PlainDialCtx<'a> {
    dial_host: &'a str,
    dial_port: u16,
    upstream: Option<&'a Upstream>,
}

fn plain_flow_has_body(flow: &PlainHttpFlow<'_>) -> bool {
    if flow.body_override.is_some() {
        return true;
    }
    let headers = flow.headers_owned.as_deref().unwrap_or(&flow.head.headers);
    content_length(headers).is_some_and(|l| l > 0) || is_chunked(headers)
}

fn build_plain_outbound_head_with_auth(
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    auth_override: Option<&str>,
    force_empty_body: bool,
) -> (String, bool) {
    let strip = flow.strip_request_encoding;
    if !force_empty_body && let Some(body) = &flow.body_override {
        let len_str = body.len().to_string();
        let headers = flow
            .headers_owned
            .get_or_insert_with(|| flow.head.headers.clone());
        headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("transfer-encoding")
                && !(strip && name.eq_ignore_ascii_case("content-encoding"))
                && !name.eq_ignore_ascii_case("content-length")
        });
        headers.push(("Content-Length".into(), len_str));
    }
    let via_http_upstream = dial.upstream.is_some_and(Upstream::is_http_proxy);
    let target = if via_http_upstream {
        format!(
            "http://{}{}",
            display_authority(dial.dial_host, dial.dial_port, "http"),
            flow.path
        )
    } else {
        flow.path.clone()
    };
    let mut outbound = format!("{} {target} HTTP/1.1\r\n", flow.method);
    let mut has_host = false;
    let mut has_connection = false;
    let mut connection_close = false;
    for (name, value) in flow.headers_owned.as_deref().unwrap_or(&flow.head.headers) {
        let strip_body_hdr = force_empty_body || flow.body_override.is_some();
        if name.eq_ignore_ascii_case("proxy-connection")
            || name.eq_ignore_ascii_case("proxy-authorization")
            || name.eq_ignore_ascii_case("proxy-authenticate")
            || (strip_body_hdr
                && (name.eq_ignore_ascii_case("content-length")
                    || name.eq_ignore_ascii_case("transfer-encoding")))
            || (strip && name.eq_ignore_ascii_case("content-encoding"))
            || (flow.websocket && name.eq_ignore_ascii_case("sec-websocket-extensions"))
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
            display_authority(&flow.host, flow.port, "http")
        ));
    }
    if via_http_upstream && let Some(auth) = auth_override {
        outbound.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    if !has_connection {
        outbound.push_str("Connection: keep-alive\r\n");
    }
    if force_empty_body {
        if plain_flow_has_body(flow) {
            outbound.push_str("Content-Length: 0\r\n");
        }
    } else if let Some(body) = &flow.body_override {
        outbound.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    outbound.push_str("\r\n");
    (outbound, connection_close)
}

async fn send_plain_request_body(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    origin: &mut OriginStream,
    flow: &PlainHttpFlow<'_>,
    encoding: &Option<String>,
) -> Result<bool> {
    if let Some(body) = &flow.body_override {
        write_all_throttled(origin, body, flow.plan.throttle_up_bps).await?;
        if flow.strip_request_encoding || flow.break_overrode_body || !flow.request_recorded {
            let headers = flow
                .headers_owned
                .as_deref()
                .unwrap_or(&flow.head.headers)
                .to_vec();
            flow.hub.replace_request(flow.id, headers, body.clone());
        }
        if !flow.request_taken {
            let _ = discard_request(client, &flow.head.headers).await;
        }
        return Ok(false);
    }
    if !flow.has_expect {
        copy_message_body(
            client,
            origin,
            &flow.head.headers,
            &flow.hub,
            flow.id,
            Direction::Request,
            encoding.clone(),
            flow.plan.throttle_up_bps,
            false,
        )
        .await?;
        return Ok(true);
    }
    Ok(false)
}

async fn send_plain_ntlm_probe(
    origin: &mut OriginStream,
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    auth_header: &str,
) -> Result<()> {
    let (probe_head, _) = build_plain_outbound_head_with_auth(flow, dial, Some(auth_header), true);
    origin.write_all(probe_head.as_bytes()).await?;
    Ok(())
}

async fn resolve_plain_407_to_type3(
    origin: &mut OriginStream,
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    creds: &super::ntlm::NtlmCredentials,
    prompt: super::ntlm::ProxyAuthPrompt,
) -> Result<String> {
    let probe_bytes = match &prompt {
        super::ntlm::ProxyAuthPrompt::Initiate(scheme) => {
            let t1 = super::ntlm::negotiate_auth_header(*scheme);
            let (probe_head, _) = build_plain_outbound_head_with_auth(flow, dial, Some(&t1), true);
            Some(probe_head.into_bytes())
        }
        super::ntlm::ProxyAuthPrompt::Challenge(..) => None,
    };
    super::ntlm::resolve_ntlm_407_with_probe(
        origin,
        creds,
        prompt,
        probe_bytes.as_deref(),
        flow.hub.response_header_timeout(),
    )
    .await
}

async fn negotiate_plain_ntlm_initial(
    origin: &mut OriginStream,
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    creds: &super::ntlm::NtlmCredentials,
) -> Result<(Option<String>, Option<(Vec<u8>, Vec<u8>)>)> {
    let t1 = super::ntlm::negotiate_auth_header(super::ntlm::NtlmHttpScheme::Ntlm);
    send_plain_ntlm_probe(origin, flow, dial, &t1).await?;
    let resp_timeout = flow.hub.response_header_timeout();
    let (head_bytes, rest) = read_header_block_with_timeout(origin, resp_timeout).await?;
    let head = parse_head(&head_bytes)?;
    let (status, _) = status_and_reason(&head.start);
    if status == 407
        && let Some(prompt) = super::ntlm::parse_proxy_authenticate_ntlm(&head.headers)
    {
        super::ntlm::drain_http_response_body(origin, &head.headers, rest).await?;
        let type3 = resolve_plain_407_to_type3(origin, flow, dial, creds, prompt).await?;
        return Ok((Some(type3), None));
    }
    if !plain_flow_has_body(flow) {
        return Ok((None, Some((head_bytes, rest))));
    }
    anyhow::bail!("上游 NTLM 代理未按预期返回 407 质询: {}", head.start.trim())
}

async fn try_upgrade_plain_407_ntlm(
    origin: &mut OriginStream,
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    resp_headers: &[(String, String)],
    resp_rest: Vec<u8>,
) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    if flow.websocket || (flow.body_override.is_none() && plain_flow_has_body(flow)) {
        return Ok(None);
    }
    let Some(creds) = dial.upstream.and_then(|u| u.ntlm_creds.as_ref()) else {
        return Ok(None);
    };
    let Some(prompt) = super::ntlm::parse_proxy_authenticate_ntlm(resp_headers) else {
        return Ok(None);
    };
    super::ntlm::drain_http_response_body(origin, resp_headers, resp_rest).await?;
    let type3 = resolve_plain_407_to_type3(origin, flow, dial, creds, prompt).await?;
    let (outbound, _) = build_plain_outbound_head_with_auth(flow, dial, Some(&type3), false);
    origin.write_all(outbound.as_bytes()).await?;
    if let Some(body) = &flow.body_override {
        write_all_throttled(origin, body, flow.plan.throttle_up_bps).await?;
    }
    let resp_timeout = flow.hub.response_header_timeout();
    let next = read_header_block_with_timeout(origin, resp_timeout)
        .await
        .context("读取 NTLM 认证后源站响应")?;
    Ok(Some(next))
}

async fn read_plain_http1_response_head(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    origin: &mut OriginStream,
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
    encoding: &Option<String>,
    request_body_copied: &mut bool,
    prefetched_resp: Option<(Vec<u8>, Vec<u8>)>,
) -> Result<(PlainRespHead, Vec<u8>, Vec<u8>)> {
    let resp_timeout = flow.hub.response_header_timeout();
    let (mut resp_bytes, mut resp_rest) = match prefetched_resp {
        Some(pair) => pair,
        None => read_header_block_with_timeout(origin, resp_timeout)
            .await
            .context("读取源站响应")?,
    };
    let mut resp = parse_head(&resp_bytes)?;
    let (mut status, mut reason) = status_and_reason(&resp.start);
    if status == 407
        && let Some((next_bytes, next_rest)) =
            try_upgrade_plain_407_ntlm(origin, flow, dial, &resp.headers, resp_rest.clone()).await?
    {
        resp_bytes = next_bytes;
        resp_rest = next_rest;
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    let mut interim_count = 0;
    while (100..=199).contains(&status) && status != 101 {
        interim_count += 1;
        if interim_count > 16 {
            anyhow::bail!("过多 1xx 中间响应");
        }
        client.write_all(&resp_bytes).await?;
        if flow.has_expect && status == 100 && !*request_body_copied && flow.body_override.is_none()
        {
            copy_message_body(
                client,
                origin,
                &flow.head.headers,
                &flow.hub,
                flow.id,
                Direction::Request,
                encoding.clone(),
                flow.plan.throttle_up_bps,
                false,
            )
            .await?;
            *request_body_copied = true;
        }
        let (next_bytes, next_rest) =
            read_header_block_prefixed_with_timeout(origin, resp_rest, resp_timeout).await?;
        resp_bytes = next_bytes;
        resp_rest = next_rest;
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    if flow.websocket {
        resp_bytes = strip_ws_extension(&resp_bytes);
        resp = parse_head(&resp_bytes)?;
        let (s, r) = status_and_reason(&resp.start);
        status = s;
        reason = r;
    }
    let raw_conn_close = header_value(&resp.headers, "connection")
        .is_some_and(|value| value.eq_ignore_ascii_case("close"));
    let mut resp_headers = resp.headers;
    if !flow.websocket {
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
        if flow.plan.cors {
            rules::ensure_cors(&mut resp_headers);
        }
    }
    flow.hub
        .set_response(flow.id, status, resp_headers.clone(), None);
    let ws_upgrade = status == 101
        && header_is_websocket(flow.headers_owned.as_deref().unwrap_or(&flow.head.headers));
    if ws_upgrade {
        flow.hub.mark_protocol(flow.id, Protocol::WebSocket);
    }
    let no_body = response_has_no_body(&flow.method, status);
    Ok((
        PlainRespHead {
            status,
            reason,
            headers: resp_headers,
            raw_conn_close,
            ws_upgrade,
            no_body,
        },
        resp_bytes,
        resp_rest,
    ))
}

async fn read_buffered_plain_response(
    origin: &mut Prefixed<OriginStream>,
    flow: &PlainHttpFlow<'_>,
    resp_head: &PlainRespHead,
    resp_cap: usize,
) -> Result<Option<(Vec<u8>, Vec<(String, String)>)>> {
    if resp_head.no_body {
        return Ok(Some((Vec::new(), Vec::new())));
    }
    if let Some(len) = content_length(&resp_head.headers) {
        if len > resp_cap {
            flow.hub
                .append_comment(flow.id, &rule_skipped_body_note(resp_cap));
            return Ok(None);
        }
        return Ok(Some((read_exact(origin, len).await?, Vec::new())));
    }
    if is_chunked(&resp_head.headers) {
        return match read_chunked_limited(origin, resp_cap).await? {
            LimitedRead::Whole {
                bytes: raw,
                trailers,
            } => Ok(Some((raw, trailers))),
            LimitedRead::Overflow { wire_prefix } => {
                origin.rewind(wire_prefix);
                flow.hub
                    .append_comment(flow.id, &rule_skipped_body_note(resp_cap));
                Ok(None)
            }
        };
    }
    match read_eof_limited(origin, resp_cap).await? {
        LimitedRead::Whole {
            bytes: raw,
            trailers,
        } => Ok(Some((raw, trailers))),
        LimitedRead::Overflow { wire_prefix } => {
            origin.rewind(wire_prefix);
            flow.hub
                .append_comment(flow.id, &rule_skipped_body_note(resp_cap));
            Ok(None)
        }
    }
}

async fn write_buffered_plain_response(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &PlainHttpFlow<'_>,
    resp_head: &mut PlainRespHead,
    raw: Vec<u8>,
    trailers: Vec<(String, String)>,
    next_body: Option<Vec<u8>>,
    encoding: Option<&str>,
) -> Result<StepOutcome> {
    if let Some(next) = next_body {
        resp_head.headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("content-encoding")
                && !name.eq_ignore_ascii_case("transfer-encoding")
                && !name.eq_ignore_ascii_case("content-length")
        });
        resp_head
            .headers
            .push(("Content-Length".into(), next.len().to_string()));
        flow.hub.replace_response(
            flow.id,
            resp_head.status,
            resp_head.headers.clone(),
            next.clone(),
        );
        if !trailers.is_empty() {
            flow.hub.record_trailers(flow.id, trailers.clone());
        }
        write_bytes_with_trailers(
            client,
            resp_head.status,
            &resp_head.reason,
            &wire_response_headers(
                &resp_head.headers,
                resp_head.status,
                flow.force_close_client,
            ),
            &next,
            &trailers,
            flow.plan.throttle_down_bps,
        )
        .await?;
        flow.hub.mark_finished(flow.id);
        return Ok(StepOutcome::Done);
    }
    resp_head.headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("transfer-encoding")
            && !name.eq_ignore_ascii_case("content-length")
    });
    if trailers.is_empty() {
        resp_head
            .headers
            .push(("Content-Length".into(), raw.len().to_string()));
    }
    flow.hub
        .replace_response_head(flow.id, resp_head.status, resp_head.headers.clone());
    if !trailers.is_empty() {
        flow.hub.record_trailers(flow.id, trailers.clone());
    }
    write_bytes_with_trailers(
        client,
        resp_head.status,
        &resp_head.reason,
        &wire_response_headers(
            &resp_head.headers,
            resp_head.status,
            flow.force_close_client,
        ),
        &raw,
        &trailers,
        flow.plan.throttle_down_bps,
    )
    .await?;
    note_decoded(&flow.hub, flow.id, Direction::Response, &raw, encoding);
    flow.hub.mark_finished(flow.id);
    Ok(StepOutcome::Done)
}

async fn try_buffered_plain_response(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    origin: &mut Prefixed<OriginStream>,
    flow: &PlainHttpFlow<'_>,
    resp_head: &mut PlainRespHead,
    resp_cap: usize,
) -> Result<StepOutcome> {
    let has_resp_hooks = !flow.websocket
        && (flow.plan.hooks.iter().any(|h| h.phase.runs_response())
            || flow.hub.has_response_interceptors(&flow.host, &flow.path));
    let needs_rewrite = !resp_head.no_body
        && (!flow.plan.response_replaces.is_empty() || !flow.plan.response_json_ops.is_empty());
    if flow.websocket
        || flow.break_response.is_some()
        || flow.hub.is_memory_pressure_active()
        || (!has_resp_hooks && !needs_rewrite)
    {
        return Ok(StepOutcome::Continue);
    }
    let Some((raw, trailers)) =
        read_buffered_plain_response(origin, flow, resp_head, resp_cap).await?
    else {
        return Ok(StepOutcome::Continue);
    };
    let encoding = header_value(&resp_head.headers, "content-encoding");
    let mut next_body = if !raw.is_empty() {
        rewrite_body(
            &flow.hub,
            flow.id,
            &raw,
            encoding.as_deref(),
            &flow.plan.response_replaces,
            &flow.plan.response_json_ops,
            Some((
                &flow.method,
                &flow.host,
                &flow.path,
                &resp_head.headers,
                Some(resp_head.status),
                flow.flow_now_ms,
            )),
        )
    } else {
        None
    };
    if has_resp_hooks {
        let flow_url = flow.current_url();
        let (mutated_body, head_changed) = apply_response_hooks(
            &flow.hub,
            flow.id,
            &flow.plan.hooks,
            &flow.method,
            &flow_url,
            &raw,
            encoding.as_deref(),
            next_body,
            &mut resp_head.status,
            &mut resp_head.headers,
        )
        .await;
        next_body = mutated_body;
        if head_changed {
            resp_head.reason = reason_phrase(resp_head.status).to_string();
        }
    }
    write_buffered_plain_response(
        client,
        flow,
        resp_head,
        raw,
        trailers,
        next_body,
        encoding.as_deref(),
    )
    .await
}

async fn try_break_plain_response(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    origin: &mut Prefixed<OriginStream>,
    flow: &PlainHttpFlow<'_>,
    resp_head: &mut PlainRespHead,
    resp_cap: usize,
) -> Result<StepOutcome> {
    let Some(ref cond) = flow.break_response else {
        return Ok(StepOutcome::Continue);
    };
    if !cond.matches_headers(&resp_head.headers) {
        return Ok(StepOutcome::Continue);
    }
    let (body, trailers) = match read_capped_body_with_trailers(
        origin,
        &resp_head.headers,
        resp_cap,
        resp_head.no_body,
    )
    .await
    {
        Ok(Some(res)) => res,
        Ok(None) => {
            flow.hub
                .set_error(flow.id, response_break_skipped_error(resp_cap));
            return Ok(StepOutcome::Continue);
        }
        Err(err) => {
            let text = format!("响应断点读 body 失败: {err}");
            flow.hub.set_error(flow.id, text.clone());
            write_static(
                client,
                &flow.hub,
                flow.id,
                502,
                "Bad Gateway",
                &[("Content-Type".into(), "text/plain".into())],
                text.as_bytes(),
            )
            .await?;
            return Ok(StepOutcome::Done);
        }
    };
    let encoding = header_value(&resp_head.headers, "content-encoding");
    let decoded = if !body.is_empty() {
        note_decoded(
            &flow.hub,
            flow.id,
            Direction::Response,
            &body,
            encoding.as_deref(),
        )
    } else {
        Vec::new()
    };
    let body_matched = if cond.needs_body() {
        cond.matches_body_capped(&decoded, resp_cap)
    } else {
        true
    };
    if !body_matched {
        if !trailers.is_empty() {
            flow.hub.record_trailers(flow.id, trailers.clone());
        }
        write_bytes_with_trailers(
            client,
            resp_head.status,
            reason_phrase(resp_head.status),
            &wire_response_headers(
                &resp_head.headers,
                resp_head.status,
                flow.force_close_client,
            ),
            &body,
            &trailers,
            flow.plan.throttle_down_bps,
        )
        .await?;
        flow.hub.mark_finished(flow.id);
        return Ok(StepOutcome::Done);
    }
    let decision = flow.hub.wait_break(flow.id, BreakSide::Response).await;
    finish_plain_response_break(client, flow, decision, resp_head, body, trailers).await
}

async fn finish_plain_response_break(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &PlainHttpFlow<'_>,
    decision: BreakDecision,
    resp_head: &mut PlainRespHead,
    body: Vec<u8>,
    trailers: Vec<(String, String)>,
) -> Result<StepOutcome> {
    if decision.drop {
        flow.hub.clear_response(flow.id);
        flow.hub.set_error(flow.id, "断点丢弃");
        flow.hub.mark_finished(flow.id);
        let _ = client.shutdown().await;
        return Ok(StepOutcome::Done);
    }
    let mut next_headers = decision
        .headers
        .unwrap_or_else(|| std::mem::take(&mut resp_head.headers));
    let replaced_body = decision.body.is_some();
    let next_body = decision.body.unwrap_or(body);
    if replaced_body {
        next_headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
    }
    let status = decision.status.unwrap_or(resp_head.status);
    let reason = reason_phrase(status);
    let active_trailers = if replaced_body { Vec::new() } else { trailers };
    if replaced_body {
        flow.hub
            .replace_response(flow.id, status, next_headers.clone(), next_body.clone());
    } else {
        flow.hub
            .replace_response_head(flow.id, status, next_headers.clone());
        if !active_trailers.is_empty() {
            flow.hub.record_trailers(flow.id, active_trailers.clone());
        }
    }
    write_bytes_with_trailers(
        client,
        status,
        reason,
        &wire_response_headers(&next_headers, status, flow.force_close_client),
        &next_body,
        &active_trailers,
        flow.plan.throttle_down_bps,
    )
    .await?;
    flow.hub.mark_finished(flow.id);
    Ok(StepOutcome::Done)
}

struct PlainConnectOutcome {
    origin: OriginStream,
    pool_key: (String, u16),
    connection_close: bool,
    prefetched_resp: Option<(Vec<u8>, Vec<u8>)>,
}

async fn connect_and_send_plain_head(
    flow: &mut PlainHttpFlow<'_>,
    dial: &PlainDialCtx<'_>,
) -> Result<PlainConnectOutcome> {
    let resolve = flow.hub.resolve_for_host(dial.dial_host);
    let pool_key = pool_key_for_upstream(
        dial.dial_host,
        dial.dial_port,
        resolve.as_ref(),
        dial.upstream,
    );
    let (mut origin, mut conn_info) = open_or_reuse_plain_origin(
        &pool_key,
        dial.dial_host,
        dial.dial_port,
        &flow.hub,
        dial.upstream,
    )
    .await?;
    origin.set_nodelay(true).ok();

    let is_ntlm_scheme = dial.upstream.is_some_and(|u| u.kind == UpstreamKind::Ntlm);
    if is_ntlm_scheme && !conn_info.reused {
        let Some(creds) = dial.upstream.and_then(|u| u.ntlm_creds.as_ref()) else {
            anyhow::bail!("NTLM 上游代理需要用户名和密码");
        };
        let (type3, prefetched_resp) =
            negotiate_plain_ntlm_initial(&mut origin, flow, dial, creds).await?;
        let (outbound, connection_close) =
            build_plain_outbound_head_with_auth(flow, dial, type3.as_deref(), false);
        if prefetched_resp.is_none() {
            origin.write_all(outbound.as_bytes()).await?;
        }
        flow.hub.set_conn_info(flow.id, conn_info);
        return Ok(PlainConnectOutcome {
            origin,
            pool_key,
            connection_close,
            prefetched_resp,
        });
    }

    let initial_auth = dial.upstream.and_then(|u| u.auth_header.as_deref());
    let (outbound, connection_close) =
        build_plain_outbound_head_with_auth(flow, dial, initial_auth, false);
    if origin.write_all(outbound.as_bytes()).await.is_err() {
        let (next_origin, next_info) =
            dial_origin_plain(dial.dial_host, dial.dial_port, &flow.hub, dial.upstream).await?;
        origin = next_origin;
        conn_info = next_info;
        origin.set_nodelay(true).ok();
        if is_ntlm_scheme {
            let Some(creds) = dial.upstream.and_then(|u| u.ntlm_creds.as_ref()) else {
                anyhow::bail!("NTLM 上游代理需要用户名和密码");
            };
            let (type3, prefetched_resp) =
                negotiate_plain_ntlm_initial(&mut origin, flow, dial, creds).await?;
            let (real_head, real_close) =
                build_plain_outbound_head_with_auth(flow, dial, type3.as_deref(), false);
            if prefetched_resp.is_none() {
                origin.write_all(real_head.as_bytes()).await?;
            }
            flow.hub.set_conn_info(flow.id, conn_info);
            return Ok(PlainConnectOutcome {
                origin,
                pool_key,
                connection_close: real_close,
                prefetched_resp,
            });
        }
        origin.write_all(outbound.as_bytes()).await?;
    }
    flow.hub.set_conn_info(flow.id, conn_info);
    Ok(PlainConnectOutcome {
        origin,
        pool_key,
        connection_close,
        prefetched_resp: None,
    })
}

pub(super) async fn forward_plain_http1(
    client: &mut Prefixed<&mut dyn AsyncStream>,
    flow: &mut PlainHttpFlow<'_>,
) -> Result<()> {
    let (dial_host, dial_port) = flow
        .dial_override
        .clone()
        .unwrap_or_else(|| (flow.host.clone(), flow.port));
    let effective_upstream = if flow.dial_override.is_some() {
        flow.hub.upstream_for_host(&dial_host)
    } else {
        flow.resolved_upstream.clone()
    };
    let dial = PlainDialCtx {
        dial_host: &dial_host,
        dial_port,
        upstream: effective_upstream.as_ref(),
    };
    let PlainConnectOutcome {
        mut origin,
        pool_key,
        connection_close,
        prefetched_resp,
    } = connect_and_send_plain_head(flow, &dial).await?;
    let encoding = header_value(
        flow.headers_owned.as_deref().unwrap_or(&flow.head.headers),
        "content-encoding",
    );
    let mut request_body_copied = if prefetched_resp.is_some() {
        false
    } else {
        send_plain_request_body(client, &mut origin, flow, &encoding).await?
    };
    let (mut resp_head, resp_bytes, resp_rest) = read_plain_http1_response_head(
        client,
        &mut origin,
        flow,
        &dial,
        &encoding,
        &mut request_body_copied,
        prefetched_resp,
    )
    .await?;
    if flow.websocket {
        client.write_all(&resp_bytes).await?;
    }
    if resp_head.ws_upgrade {
        let copied = copy_with_messages(client, &mut origin, &flow.hub, flow.id, &resp_rest).await;
        flow.hub.mark_finished(flow.id);
        copied?;
        return Ok(());
    }
    if !flow.plan.response_delay.is_zero() && !flow.websocket {
        tokio::time::sleep(flow.plan.response_delay).await;
    }
    let mut origin = Prefixed {
        prefix: resp_rest,
        pos: 0,
        inner: origin,
    };
    let resp_cap = flow.hub.limits().body_cap;
    if matches!(
        try_buffered_plain_response(client, &mut origin, flow, &mut resp_head, resp_cap).await?,
        StepOutcome::Done
    ) {
        return Ok(());
    }
    if matches!(
        try_break_plain_response(client, &mut origin, flow, &mut resp_head, resp_cap).await?,
        StepOutcome::Done
    ) {
        return Ok(());
    }
    if !flow.websocket {
        let head = render_response_head(
            resp_head.status,
            &resp_head.reason,
            &wire_response_headers(
                &resp_head.headers,
                resp_head.status,
                flow.force_close_client,
            ),
        );
        client.write_all(head.as_bytes()).await?;
    }
    let resp_encoding = header_value(&resp_head.headers, "content-encoding");
    let reusable = copy_message_body(
        &mut origin,
        client,
        &resp_head.headers,
        &flow.hub,
        flow.id,
        Direction::Response,
        resp_encoding,
        flow.plan.throttle_down_bps,
        resp_head.no_body,
    )
    .await?;
    flow.hub.mark_finished(flow.id);
    let req_has_body =
        content_length(&flow.head.headers).is_some_and(|l| l > 0) || is_chunked(&flow.head.headers);
    let request_body_settled =
        !flow.has_expect || !req_has_body || request_body_copied || flow.body_override.is_some();
    if reusable
        && request_body_settled
        && !connection_close
        && !resp_head.raw_conn_close
        && resp_head.status != 101
        && let Some(stream) = origin.into_idle()
        && let Some(tcp) = stream.into_tcp()
    {
        flow.hub.park_idle(pool_key, tcp).await;
    }
    Ok(())
}
