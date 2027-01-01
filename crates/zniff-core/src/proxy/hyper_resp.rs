use super::*;

pub(super) struct HyperResponseCtx {
    pub(super) websocket: bool,
    pub(super) req_method: Method,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) scheme: String,
    pub(super) path: String,
    pub(super) flow_now_ms: u64,
    pub(super) throttle_down_bps: Option<u64>,
    pub(super) break_response: Option<rules::BreakCondition>,
    pub(super) response_ops: Vec<rules::HeaderOp>,
    pub(super) response_replaces: Vec<(String, String)>,
    pub(super) response_json_ops: Vec<rules::JsonOp>,
    pub(super) req_hooks: Vec<rules::HookSpec>,
    pub(super) cors: bool,
}

struct BufferedRespState {
    resp_encoding: Option<String>,
    no_resp_body: bool,
    has_resp_hooks: bool,
}

pub(super) async fn handle_hyper_response(
    hub: Arc<Hub>,
    id: u64,
    response: Response<Incoming>,
    ctx: HyperResponseCtx,
) -> Result<Response<RecordingBody<Incoming>>> {
    let resp_encoding = response
        .headers()
        .get(http::header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let (mut parts, body) = response.into_parts();
    apply_response_header_rules(&mut parts, &ctx);

    let has_resp_hooks = !ctx.websocket
        && (ctx.req_hooks.iter().any(|h| h.phase.runs_response())
            || hub.has_response_interceptors(&ctx.host, &ctx.path));
    let no_resp_body = response_has_no_body(ctx.req_method.as_str(), parts.status.as_u16());
    let should_buffer = !ctx.websocket
        && ctx.break_response.is_none()
        && !hub.is_memory_pressure_active()
        && (has_resp_hooks
            || (!no_resp_body
                && (!ctx.response_replaces.is_empty() || !ctx.response_json_ops.is_empty())));

    if should_buffer {
        let state = BufferedRespState {
            resp_encoding: resp_encoding.clone(),
            no_resp_body,
            has_resp_hooks,
        };
        return try_buffered_hyper_response(&hub, id, &mut parts, body, &state, &ctx).await;
    }

    if let Some(cond) = ctx.break_response
        && !ctx.websocket
        && cond.matches_headers(&header_pairs(&parts.headers))
    {
        return hold_hyper_response(hub, id, parts, body, resp_encoding, cond)
            .await
            .map(|res| res.map(|b| b.with_throttle(ctx.throttle_down_bps)));
    }
    hub.set_response(
        id,
        parts.status.as_u16(),
        header_pairs(&parts.headers),
        None,
    );
    let body = if ctx.websocket {
        RecordingBody::passthrough(body)
    } else {
        RecordingBody::new(body, hub, id, Direction::Response, resp_encoding.as_deref())
            .with_throttle(ctx.throttle_down_bps)
    };
    Ok(Response::from_parts(parts, body))
}

fn apply_response_header_rules(parts: &mut http::response::Parts, ctx: &HyperResponseCtx) {
    if ctx.websocket {
        parts
            .headers
            .remove(HeaderName::from_static("sec-websocket-extensions"));
        return;
    }
    if ctx.response_ops.is_empty() && !ctx.cors {
        return;
    }
    let mut pairs = header_pairs(&parts.headers);
    let expanded_res = expand_header_ops_for_flow(
        &ctx.response_ops,
        &crate::rule_vars::VarContext {
            method: ctx.req_method.as_str(),
            host: &ctx.host,
            target: &ctx.path,
            headers: &pairs,
            body: &[],
            status: Some(parts.status.as_u16()),
            now_ms: ctx.flow_now_ms,
        },
        false,
    );
    rules::apply_header_ops(&mut pairs, &expanded_res);
    if ctx.cors {
        rules::ensure_cors(&mut pairs);
    }
    replace_header_map(&mut parts.headers, &pairs);
}

async fn try_buffered_hyper_response(
    hub: &Arc<Hub>,
    id: u64,
    parts: &mut http::response::Parts,
    body: Incoming,
    state: &BufferedRespState,
    ctx: &HyperResponseCtx,
) -> Result<Response<RecordingBody<Incoming>>> {
    let resp_cap = hub.limits().body_cap;
    let known = parts
        .headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.parse::<usize>().ok());
    if known.is_some_and(|len| len > resp_cap) {
        hub.append_comment(id, &rule_skipped_body_note(resp_cap));
        return Ok(stream_passthrough_response(
            hub, id, parts, body, state, ctx,
        ));
    }
    if state.no_resp_body || body.is_end_stream() || known == Some(0) {
        if state.has_resp_hooks
            && let Some(res) = handle_empty_response_hooks(hub, id, parts, state, ctx).await?
        {
            return Ok(res);
        }
        return Ok(stream_passthrough_response(
            hub, id, parts, body, state, ctx,
        ));
    }
    match take_limited(body, resp_cap).await? {
        Take::Whole {
            bytes: raw,
            trailers,
        } => finalize_whole_hyper_response(hub, id, parts, (raw, trailers), state, ctx).await,
        Take::Overflow { prefix, rest } => {
            hub.append_comment(id, &rule_skipped_body_note(resp_cap));
            hub.set_response(
                id,
                parts.status.as_u16(),
                header_pairs(&parts.headers),
                None,
            );
            let stream = RecordingBody::stream_with_prefix(
                prefix,
                rest,
                hub.clone(),
                id,
                Direction::Response,
                state.resp_encoding.as_deref(),
            )
            .with_throttle(ctx.throttle_down_bps);
            Ok(Response::from_parts(parts.clone(), stream))
        }
    }
}

fn stream_passthrough_response(
    hub: &Arc<Hub>,
    id: u64,
    parts: &http::response::Parts,
    body: Incoming,
    state: &BufferedRespState,
    ctx: &HyperResponseCtx,
) -> Response<RecordingBody<Incoming>> {
    hub.set_response(
        id,
        parts.status.as_u16(),
        header_pairs(&parts.headers),
        None,
    );
    let body = RecordingBody::new(
        body,
        hub.clone(),
        id,
        Direction::Response,
        state.resp_encoding.as_deref(),
    )
    .with_throttle(ctx.throttle_down_bps);
    Response::from_parts(parts.clone(), body)
}

async fn handle_empty_response_hooks(
    hub: &Arc<Hub>,
    id: u64,
    parts: &http::response::Parts,
    state: &BufferedRespState,
    ctx: &HyperResponseCtx,
) -> Result<Option<Response<RecordingBody<Incoming>>>> {
    let mut status_code = parts.status.as_u16();
    let mut resp_pairs = header_pairs(&parts.headers);
    let flow_url = format!(
        "{}://{}{}",
        ctx.scheme,
        display_authority(&ctx.host, ctx.port, &ctx.scheme),
        ctx.path
    );
    let (mutated_body, head_changed) = apply_response_hooks(
        hub,
        id,
        &ctx.req_hooks,
        ctx.req_method.as_str(),
        &flow_url,
        &[],
        state.resp_encoding.as_deref(),
        None,
        &mut status_code,
        &mut resp_pairs,
    )
    .await;
    if mutated_body.is_none() && !head_changed {
        return Ok(None);
    }
    let next_bytes = mutated_body.unwrap_or_default();
    let next_status = StatusCode::from_u16(status_code).unwrap_or(parts.status);
    resp_pairs.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("content-encoding")
            && !name.eq_ignore_ascii_case("transfer-encoding")
            && !name.eq_ignore_ascii_case("content-length")
    });
    if !state.no_resp_body || !next_bytes.is_empty() {
        resp_pairs.push(("Content-Length".into(), next_bytes.len().to_string()));
    }
    synthetic_headers(hub, id, next_status, resp_pairs, next_bytes)
        .map(|res| res.map(|b| b.with_throttle(ctx.throttle_down_bps)))
        .map(Some)
}

async fn finalize_whole_hyper_response(
    hub: &Arc<Hub>,
    id: u64,
    parts: &mut http::response::Parts,
    captured: (Bytes, Option<HeaderMap>),
    state: &BufferedRespState,
    ctx: &HyperResponseCtx,
) -> Result<Response<RecordingBody<Incoming>>> {
    let (raw, trailers) = captured;
    let mut status_code = parts.status.as_u16();
    let mut resp_pairs = header_pairs(&parts.headers);
    let mut next_body = if !raw.is_empty() {
        rewrite_body(
            hub,
            id,
            &raw,
            state.resp_encoding.as_deref(),
            &ctx.response_replaces,
            &ctx.response_json_ops,
            Some((
                ctx.req_method.as_str(),
                &ctx.host,
                &ctx.path,
                &resp_pairs,
                Some(status_code),
                ctx.flow_now_ms,
            )),
        )
    } else {
        None
    };
    let mut head_changed = false;
    if state.has_resp_hooks {
        let flow_url = format!(
            "{}://{}{}",
            ctx.scheme,
            display_authority(&ctx.host, ctx.port, &ctx.scheme),
            ctx.path
        );
        let (mutated_body, changed) = apply_response_hooks(
            hub,
            id,
            &ctx.req_hooks,
            ctx.req_method.as_str(),
            &flow_url,
            &raw,
            state.resp_encoding.as_deref(),
            next_body,
            &mut status_code,
            &mut resp_pairs,
        )
        .await;
        next_body = mutated_body;
        head_changed = changed;
    }
    if let Some(next) = next_body {
        if head_changed {
            parts.status = StatusCode::from_u16(status_code).unwrap_or(parts.status);
            replace_header_map(&mut parts.headers, &resp_pairs);
        }
        parts.headers.remove(http::header::CONTENT_ENCODING);
        parts.headers.remove(http::header::TRANSFER_ENCODING);
        parts.headers.remove(http::header::CONTENT_LENGTH);
        if let Ok(value) = http::HeaderValue::from_str(&next.len().to_string()) {
            parts.headers.insert(http::header::CONTENT_LENGTH, value);
        }
        let res = synthetic_headers(hub, id, parts.status, header_pairs(&parts.headers), next)
            .map(|res| res.map(|b| b.with_throttle(ctx.throttle_down_bps)))?;
        if let Some(ref t) = trailers {
            hub.record_trailers(id, header_pairs(t));
        }
        return Ok(res);
    }
    if head_changed {
        parts.status = StatusCode::from_u16(status_code).unwrap_or(parts.status);
        replace_header_map(&mut parts.headers, &resp_pairs);
    }
    parts.headers.remove(http::header::TRANSFER_ENCODING);
    if trailers.is_none() {
        parts.headers.remove(http::header::CONTENT_LENGTH);
        if let Ok(value) = http::HeaderValue::from_str(&raw.len().to_string()) {
            parts.headers.insert(http::header::CONTENT_LENGTH, value);
        }
    }
    hub.set_response(
        id,
        parts.status.as_u16(),
        header_pairs(&parts.headers),
        None,
    );
    if let Some(ref t) = trailers {
        hub.record_trailers(id, header_pairs(t));
    }
    note_decoded(
        hub,
        id,
        Direction::Response,
        &raw,
        state.resp_encoding.as_deref(),
    );
    hub.mark_finished(id);
    Ok(Response::from_parts(
        parts.clone(),
        RecordingBody::from_bytes_with_trailers(raw, trailers).with_throttle(ctx.throttle_down_bps),
    ))
}
