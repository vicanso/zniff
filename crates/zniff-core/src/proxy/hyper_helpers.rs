#[allow(unused_imports)]
use super::*;

pub(super) async fn hold_hyper_response(
    hub: Arc<Hub>,
    id: u64,
    parts: http::response::Parts,
    body: Incoming,
    encoding: Option<String>,
    cond: rules::BreakCondition,
) -> Result<Response<RecordingBody<Incoming>>> {
    let body_cap = hub.limits().body_cap;
    let too_big = parts
        .headers
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.parse::<usize>().ok())
        .is_some_and(|len| len > body_cap);
    if too_big {
        hub.set_error(id, response_break_skipped_error(body_cap));
        hub.set_response(
            id,
            parts.status.as_u16(),
            header_pairs(&parts.headers),
            None,
        );
        let body = RecordingBody::new(body, hub, id, Direction::Response, encoding.as_deref());
        return Ok(Response::from_parts(parts, body));
    }
    match take_limited(body, body_cap).await? {
        Take::Overflow { prefix, rest } => {
            hub.set_error(id, response_break_skipped_error(body_cap));
            hub.set_response(
                id,
                parts.status.as_u16(),
                header_pairs(&parts.headers),
                None,
            );
            note_decoded(&hub, id, Direction::Response, &prefix, encoding.as_deref());
            let body = RecordingBody::prefixed(
                prefix,
                rest,
                hub,
                id,
                Direction::Response,
                encoding.as_deref(),
            );
            Ok(Response::from_parts(parts, body))
        }
        Take::Whole { bytes, trailers } => {
            let decoded = note_decoded(&hub, id, Direction::Response, &bytes, encoding.as_deref());
            hub.set_response(
                id,
                parts.status.as_u16(),
                header_pairs(&parts.headers),
                None,
            );
            if let Some(ref t) = trailers {
                hub.record_trailers(id, header_pairs(t));
            }
            if cond.needs_body() && !cond.matches_body_capped(&decoded, body_cap) {
                hub.mark_finished(id);
                return Ok(Response::from_parts(
                    parts,
                    RecordingBody::from_bytes_with_trailers(bytes, trailers),
                ));
            }
            let decision = hub.wait_break(id, BreakSide::Response).await;
            if decision.drop {
                hub.clear_response(id);
                hub.set_error(id, "断点丢弃");
                hub.mark_finished(id);
                anyhow::bail!("断点丢弃");
            }
            let status = decision.status.unwrap_or(parts.status.as_u16());
            let mut headers = decision
                .headers
                .unwrap_or_else(|| header_pairs(&parts.headers));
            let replaced_body = decision.body.is_some();
            let had_original_body = !bytes.is_empty();
            let body = decision.body.unwrap_or_else(|| bytes.to_vec());
            if replaced_body {
                headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-encoding"));
            }
            headers.retain(|(name, _)| {
                !name.eq_ignore_ascii_case("content-length")
                    && !name.eq_ignore_ascii_case("transfer-encoding")
            });
            let active_trailers = if replaced_body { None } else { trailers };
            if active_trailers.is_none() {
                headers.push(("Content-Length".into(), body.len().to_string()));
            }
            if replaced_body {
                hub.replace_response(id, status, headers.clone(), body.clone());
                if !had_original_body && !body.is_empty() {
                    hub.add_transfer(id, Direction::Response, body.len() as u64);
                }
            } else {
                hub.replace_response_head(id, status, headers.clone());
                if let Some(ref t) = active_trailers {
                    hub.record_trailers(id, header_pairs(t));
                }
            }
            hub.mark_finished(id);
            response_from_headers_with_trailers(status, &headers, &body, active_trailers)
        }
    }
}

pub(super) enum Take {
    Whole {
        bytes: Bytes,
        trailers: Option<HeaderMap>,
    },
    Overflow {
        prefix: Bytes,
        rest: Incoming,
    },
}

pub(super) async fn take_limited(mut body: Incoming, cap: usize) -> Result<Take> {
    let mut buf = Vec::new();
    let mut trailers: Option<HeaderMap> = None;
    loop {
        match body.frame().await {
            Some(Ok(frame)) => match frame.into_data() {
                Ok(data) => {
                    if buf.len().saturating_add(data.len()) > cap {
                        buf.extend_from_slice(&data);
                        return Ok(Take::Overflow {
                            prefix: Bytes::from(buf),
                            rest: body,
                        });
                    }
                    buf.extend_from_slice(&data);
                }
                Err(frame) => {
                    if let Ok(t) = frame.into_trailers()
                        && !t.is_empty()
                    {
                        let slot = trailers.get_or_insert_with(HeaderMap::new);
                        for (name, val) in &t {
                            slot.append(name.clone(), val.clone());
                        }
                    }
                }
            },
            Some(Err(err)) => return Err(anyhow!("读取响应体: {err}")),
            None => {
                return Ok(Take::Whole {
                    bytes: Bytes::from(buf),
                    trailers,
                });
            }
        }
    }
}

pub(super) fn response_from_headers(
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> Result<Response<RecordingBody<Incoming>>> {
    response_from_headers_with_trailers(status, headers, body, None)
}

fn response_from_headers_with_trailers(
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
    trailers: Option<HeaderMap>,
) -> Result<Response<RecordingBody<Incoming>>> {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(code);
    let mut saw_length = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length") {
            saw_length = true;
        }
        builder = builder.header(name, value);
    }
    if !saw_length && trailers.is_none() {
        builder = builder.header(http::header::CONTENT_LENGTH, body.len().to_string());
    }
    builder
        .body(RecordingBody::from_bytes_with_trailers(
            Bytes::copy_from_slice(body),
            trailers,
        ))
        .context("组装断点响应")
}

pub(super) async fn drain_and_record_request(
    hub: &Arc<Hub>,
    id: u64,
    mut body: Incoming,
    encoding: Option<&str>,
) -> Result<()> {
    let mut decoder = Decoder::from_header_with_cap(encoding, hub.limits().body_cap);
    let early = decoder.error().map(str::to_string);
    loop {
        match body.frame().await {
            Some(Ok(frame)) => {
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                if data.is_empty() {
                    continue;
                }
                let decoded = decoder.push(&data);
                hub.record_chunk(id, Direction::Request, data.len() as u64, &decoded, None);
            }
            Some(Err(err)) => return Err(anyhow!("读取请求体: {err}")),
            None => {
                let tail = decoder.finish();
                let error = decoder.error().map(str::to_string).or(early);
                hub.record_chunk(id, Direction::Request, 0, &tail, error.as_deref());
                if decoder.truncated() {
                    hub.mark_body_truncated(id, Direction::Request);
                }
                return Ok(());
            }
        }
    }
}

pub(super) async fn collect_frames_capped<B>(mut body: B, cap: usize) -> Result<Bytes>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: std::fmt::Display,
{
    let mut buf = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|err| anyhow!("读取请求体: {err}"))?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if buf.len().saturating_add(data.len()) > cap {
            anyhow::bail!("请求体超过 {} MB 缓冲上限", cap / (1024 * 1024));
        }
        buf.extend_from_slice(&data);
    }
    Ok(Bytes::from(buf))
}

pub(super) async fn collect_request_bytes_capped(
    hub: &Arc<Hub>,
    id: u64,
    body: Incoming,
    encoding: Option<&str>,
    cap: usize,
) -> Result<Bytes> {
    let raw = collect_frames_capped(body, cap).await?;
    note_decoded(hub, id, Direction::Request, &raw, encoding);
    Ok(raw)
}

pub(super) async fn drain_incoming(mut body: Incoming) -> Result<()> {
    while let Some(frame) = body.frame().await {
        frame.map_err(|err| anyhow!("丢掉请求体: {err}"))?;
    }
    Ok(())
}

/// Decodes `Content-Encoding`, then applies text replacements. `None` keeps
/// the wire bytes: binary, a failed decode, or a body the pairs do not change.
pub(super) fn current_decoded_request_body(
    hub: &Hub,
    id: u64,
    body_override: Option<&[u8]>,
    override_is_decoded: bool,
    encoding: Option<&str>,
) -> Vec<u8> {
    if override_is_decoded {
        return body_override.map(<[u8]>::to_vec).unwrap_or_default();
    }
    if let Some(recorded) = hub.request_body_snapshot(id) {
        if !recorded.is_empty() {
            return recorded;
        }
        return body_override.map(<[u8]>::to_vec).unwrap_or_default();
    }
    let Some(raw) = body_override else {
        return Vec::new();
    };
    decode_body_for_hook(raw, encoding, hub.limits().body_cap).unwrap_or_else(|| raw.to_vec())
}

pub(super) fn expand_header_ops_for_flow(
    ops: &[rules::HeaderOp],
    ctx: &crate::rule_vars::VarContext<'_>,
    only_req_context: bool,
) -> Vec<rules::HeaderOp> {
    if ops.is_empty() {
        return Vec::new();
    }
    crate::rule_vars::expand_header_ops(ops, ctx, only_req_context)
}

pub(super) fn decode_body_for_hook(
    raw: &[u8],
    encoding: Option<&str>,
    body_cap: usize,
) -> Option<Vec<u8>> {
    if raw.len() > body_cap {
        return None;
    }
    let mut decoder = Decoder::from_header_with_cap(encoding, body_cap);
    let mut decoded = decoder.push(raw);
    decoded.extend(decoder.finish());
    if decoded.len() > body_cap {
        decoded.truncate(body_cap);
    }
    decoder.error().is_none().then_some(decoded)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn apply_response_hooks(
    hub: &Hub,
    id: u64,
    specs: &[rules::HookSpec],
    method: &str,
    url: &str,
    raw: &[u8],
    encoding: Option<&str>,
    mut rewritten: Option<Vec<u8>>,
    status: &mut u16,
    resp_headers: &mut Vec<(String, String)>,
) -> (Option<Vec<u8>>, bool) {
    let (host, path) = split_url_host_path(url);
    if !specs.iter().any(|h| h.phase.runs_response())
        && !hub.has_response_interceptors(&host, &path)
    {
        return (rewritten, false);
    }
    let plain_for_hook = match rewritten.as_ref() {
        Some(bytes) => bytes.clone(),
        None => decode_body_for_hook(raw, encoding, hub.limits().body_cap)
            .unwrap_or_else(|| raw.to_vec()),
    };
    let Some(hook_mut) = hub
        .run_response_hooks(ResponseHookInput {
            flow_id: id,
            specs,
            method,
            url,
            status: *status,
            headers: resp_headers,
            body: &plain_for_hook,
        })
        .await
    else {
        return (rewritten, false);
    };
    let mut head_changed = false;
    if let Some(next_status) = hook_mut.status {
        *status = next_status;
        head_changed = true;
    }
    if let Some(next_headers) = hook_mut.headers {
        *resp_headers = next_headers;
        head_changed = true;
    }
    if let Some(next_body) = hook_mut.body {
        rewritten = Some(next_body);
    }
    (rewritten, head_changed)
}

pub(super) type BodyVarInfo<'a> = (
    &'a str,
    &'a str,
    &'a str,
    &'a [(String, String)],
    Option<u16>,
    u64,
);

pub(super) fn rewrite_body(
    hub: &Hub,
    id: u64,
    raw: &[u8],
    encoding: Option<&str>,
    pairs: &[(String, String)],
    json_ops: &[rules::JsonOp],
    var_info: Option<BodyVarInfo<'_>>,
) -> Option<Vec<u8>> {
    let body_cap = hub.limits().body_cap;
    if (pairs.is_empty() && json_ops.is_empty()) || raw.len() > body_cap {
        if !json_ops.is_empty() && raw.len() > body_cap {
            hub.append_comment(id, &json_rule_skipped_body_note(body_cap));
        }
        return None;
    }
    let mut decoder = Decoder::from_header_with_cap(encoding, body_cap);
    let mut decoded = decoder.push(raw);
    decoded.extend(decoder.finish());
    if decoder.error().is_some() {
        if !json_ops.is_empty() {
            hub.append_comment(id, "[json rule skipped: content-encoding decode failed]");
        }
        return None;
    }
    let (eff_pairs, eff_json_ops) =
        if let Some((method, host, path, headers, status, now_ms)) = var_info {
            let ctx = crate::rule_vars::VarContext {
                method,
                host,
                target: path,
                headers,
                body: &decoded,
                status,
                now_ms,
            };
            (
                std::borrow::Cow::Owned(crate::rule_vars::expand_replaces(pairs, &ctx)),
                std::borrow::Cow::Owned(crate::rule_vars::expand_json_ops(json_ops, &ctx)),
            )
        } else {
            (
                std::borrow::Cow::Borrowed(pairs),
                std::borrow::Cow::Borrowed(json_ops),
            )
        };
    let mut changed = false;
    if let Some(next) = rules::apply_replaces(&decoded, &eff_pairs) {
        decoded = next;
        changed = true;
    }
    if !eff_json_ops.is_empty() {
        match rules::apply_json_ops(&decoded, &eff_json_ops) {
            Ok(Some(next)) => {
                decoded = next;
                changed = true;
            }
            Ok(None) => {}
            Err(reason) => {
                hub.append_comment(id, &format!("[json rule skipped: {reason}]"));
            }
        }
    }
    changed.then_some(decoded)
}

pub(super) fn note_decoded(
    hub: &Hub,
    id: u64,
    direction: Direction,
    raw: &[u8],
    encoding: Option<&str>,
) -> Vec<u8> {
    let mut decoder = Decoder::from_header_with_cap(encoding, hub.limits().body_cap);
    let early = decoder.error().map(|err| err.to_string());
    let mut decoded = decoder.push(raw);
    let tail = decoder.finish();
    if !tail.is_empty() {
        decoded.extend(tail);
    }
    let error = decoder.error().map(|err| err.to_string()).or(early);
    hub.record_chunk(id, direction, raw.len() as u64, &decoded, error.as_deref());
    if decoder.truncated() {
        hub.mark_body_truncated(id, direction);
    }
    let cap = hub.limits().body_cap;
    if decoded.len() > cap {
        decoded.truncate(cap);
    }
    decoded
}

pub(super) struct SyntheticResponseMods<'a> {
    pub(super) method: &'a str,
    pub(super) host: &'a str,
    pub(super) path: &'a str,
    pub(super) flow_now_ms: u64,
    pub(super) cors: bool,
    pub(super) response_ops: &'a [rules::HeaderOp],
    pub(super) response_replaces: &'a [(String, String)],
    pub(super) response_json_ops: &'a [rules::JsonOp],
}

pub(super) fn prepare_synthetic_response(
    hub: &Hub,
    id: u64,
    status: u16,
    mut headers: Vec<(String, String)>,
    mut body: Vec<u8>,
    mods: &SyntheticResponseMods<'_>,
) -> (Vec<(String, String)>, Vec<u8>) {
    if !body.is_empty()
        && (!mods.response_replaces.is_empty() || !mods.response_json_ops.is_empty())
        && let Some(rewritten) = rewrite_body(
            hub,
            id,
            &body,
            None,
            mods.response_replaces,
            mods.response_json_ops,
            Some((
                mods.method,
                mods.host,
                mods.path,
                &headers,
                Some(status),
                mods.flow_now_ms,
            )),
        )
    {
        body = rewritten;
    }
    headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case("content-length")
            && !name.eq_ignore_ascii_case("transfer-encoding")
            && !name.eq_ignore_ascii_case("content-encoding")
    });
    headers.push(("Content-Length".into(), body.len().to_string()));
    if mods.cors {
        rules::ensure_cors(&mut headers);
    }
    let expanded = expand_header_ops_for_flow(
        mods.response_ops,
        &crate::rule_vars::VarContext {
            method: mods.method,
            host: mods.host,
            target: mods.path,
            headers: &headers,
            body: &body,
            status: Some(status),
            now_ms: mods.flow_now_ms,
        },
        false,
    );
    rules::apply_header_ops(&mut headers, &expanded);
    (headers, body)
}

pub(super) struct SyntheticHttpResponse {
    pub(super) status: u16,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
}

pub(super) fn resolve_har_replay_response(
    hub: &Hub,
    id: u64,
    file: &std::path::Path,
    fallback: bool,
    mods: &SyntheticResponseMods<'_>,
) -> Option<SyntheticHttpResponse> {
    match hub.resolve_har_replay(file, mods.method, mods.host, mods.path) {
        Ok(Some(resp)) => {
            let (headers, body) =
                prepare_synthetic_response(hub, id, resp.status, resp.headers, resp.body, mods);
            Some(SyntheticHttpResponse {
                status: resp.status,
                headers,
                body,
            })
        }
        Ok(None) if fallback => {
            hub.append_comment(id, "replay-har(fallback)");
            None
        }
        Ok(None) => {
            let msg = "replay-har 未命中匹配记录".to_string();
            let headers = vec![("Content-Type".into(), "text/plain; charset=utf-8".into())];
            let (headers, body) =
                prepare_synthetic_response(hub, id, 404, headers, msg.into_bytes(), mods);
            Some(SyntheticHttpResponse {
                status: 404,
                headers,
                body,
            })
        }
        Err(crate::har_replay::HarReplayError::NotFound(_)) if fallback => {
            hub.append_comment(id, "replay-har(fallback)");
            None
        }
        Err(err) => {
            let text = err.message();
            hub.set_error(id, text.clone());
            let headers = vec![("Content-Type".into(), "text/plain; charset=utf-8".into())];
            let (headers, body) =
                prepare_synthetic_response(hub, id, 502, headers, text.into_bytes(), mods);
            Some(SyntheticHttpResponse {
                status: 502,
                headers,
                body,
            })
        }
    }
}

pub(super) fn mapped_file_response(
    hub: &Arc<Hub>,
    id: u64,
    file: Option<&std::path::Path>,
    status: u16,
    response_ops: &[rules::HeaderOp],
    cors: bool,
) -> Result<Response<RecordingBody<Incoming>>> {
    let Some(file) = file else {
        let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
        let mut headers = vec![("Content-Length".into(), "0".into())];
        if cors {
            rules::ensure_cors(&mut headers);
        }
        rules::apply_header_ops(&mut headers, response_ops);
        return synthetic_headers(hub, id, code, headers, Vec::new());
    };
    match std::fs::read(file) {
        Ok(body) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            let mut headers = vec![
                ("Content-Type".into(), file_type(file).to_string()),
                ("Content-Length".into(), body.len().to_string()),
            ];
            if cors {
                rules::ensure_cors(&mut headers);
            }
            rules::apply_header_ops(&mut headers, response_ops);
            synthetic_headers(hub, id, code, headers, body)
        }
        Err(err) => {
            let text = format!("map-local 读不到文件: {err}");
            hub.set_error(id, text.clone());
            synthetic_response(
                hub,
                id,
                StatusCode::BAD_GATEWAY,
                "text/plain",
                text.into_bytes(),
            )
        }
    }
}

pub(super) fn synthetic_response(
    hub: &Arc<Hub>,
    id: u64,
    status: StatusCode,
    content_type: &str,
    body: Vec<u8>,
) -> Result<Response<RecordingBody<Incoming>>> {
    let headers = vec![
        ("Content-Type".into(), content_type.to_string()),
        ("Content-Length".into(), body.len().to_string()),
    ];
    synthetic_headers(hub, id, status, headers, body)
}

pub(super) fn synthetic_headers(
    hub: &Arc<Hub>,
    id: u64,
    status: StatusCode,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Result<Response<RecordingBody<Incoming>>> {
    hub.set_response(id, status.as_u16(), headers.clone(), None);
    if !body.is_empty() {
        hub.record_chunk(id, Direction::Response, body.len() as u64, &body, None);
    }
    hub.mark_finished(id);
    response_from_headers(status.as_u16(), &headers, &body)
}

pub(super) fn replace_header_map(headers: &mut HeaderMap, pairs: &[(String, String)]) {
    headers.clear();
    for (name, value) in pairs {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        let Ok(value) = http::HeaderValue::from_bytes(value.as_bytes()) else {
            continue;
        };
        headers.append(name, value);
    }
}

pub(super) struct RemoteFetchReq<'a> {
    pub(super) scheme: &'a str,
    pub(super) host: &'a str,
    pub(super) port: u16,
    pub(super) path: &'a str,
    pub(super) headers: &'a HeaderMap,
    pub(super) websocket: bool,
    pub(super) upstream: Option<&'a Upstream>,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn fetch_remote(
    hub: &Arc<Hub>,
    method: Method,
    scheme: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &HeaderMap,
    body: RecordingBody<Incoming>,
    websocket: bool,
) -> Result<(Response<Incoming>, crate::session::ConnInfo)> {
    let upstream = hub.upstream_for(host, path);
    fetch_remote_with_upstream(
        hub,
        method,
        RemoteFetchReq {
            scheme,
            host,
            port,
            path,
            headers,
            websocket,
            upstream: upstream.as_ref(),
        },
        body,
    )
    .await
}

pub(super) async fn fetch_remote_with_upstream(
    hub: &Arc<Hub>,
    method: Method,
    req: RemoteFetchReq<'_>,
    body: RecordingBody<Incoming>,
) -> Result<(Response<Incoming>, crate::session::ConnInfo)> {
    if req.scheme == "https" {
        let alpn = if req.websocket {
            vec![b"http/1.1".to_vec()]
        } else {
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        };
        let (tls, selected, conn_info) =
            connect_origin_with_upstream(req.host, req.port, &alpn, hub, req.upstream).await?;
        let is_h2 = selected == b"h2";
        let resp = fetch_on_stream(tls, method, &req, body, is_h2).await?;
        Ok((resp, conn_info))
    } else {
        let (tcp, conn_info) =
            dial_timed_with_upstream(req.host, req.port, hub, req.upstream, false).await?;
        let resp = fetch_on_stream(tcp, method, &req, body, false).await?;
        Ok((resp, conn_info))
    }
}

async fn fetch_on_stream<IO>(
    io: IO,
    method: Method,
    req: &RemoteFetchReq<'_>,
    body: RecordingBody<Incoming>,
    is_h2: bool,
) -> Result<Response<Incoming>>
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let authority = display_authority(req.host, req.port, req.scheme);
    let via_http_upstream =
        req.upstream.is_some_and(Upstream::is_http_proxy) && req.scheme == "http";
    let target_uri = if via_http_upstream {
        absolute_uri(req.scheme, &authority, req.path)?
    } else {
        let p = if req.path.is_empty() { "/" } else { req.path };
        p.parse::<Uri>().context("组装上游 URI")?
    };
    let mut outbound = Request::builder()
        .method(method)
        .uri(target_uri)
        .body(body)
        .context("组装映射请求")?;
    *outbound.headers_mut() = req.headers.clone();
    strip_hop_by_hop(outbound.headers_mut(), req.websocket);
    if via_http_upstream
        && let Some(auth) = req.upstream.and_then(|u| u.auth_header.as_deref())
        && let Ok(val) = http::HeaderValue::from_str(auth)
    {
        outbound
            .headers_mut()
            .insert(http::header::PROXY_AUTHORIZATION, val);
    }
    if req.websocket {
        outbound
            .headers_mut()
            .remove(HeaderName::from_static("sec-websocket-extensions"));
    } else if !is_h2 {
        outbound.headers_mut().insert(
            http::header::CONNECTION,
            http::HeaderValue::from_static("close"),
        );
    }
    if let Ok(value) = http::HeaderValue::from_str(&authority) {
        outbound.headers_mut().insert(http::header::HOST, value);
    }
    if is_h2 {
        let (mut sender, connection) =
            hyper::client::conn::http2::Builder::new(TokioExecutor::new())
                .handshake::<_, RecordingBody<Incoming>>(TokioIo::new(io))
                .await
                .context("映射 HTTP/2 连接")?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        sender.ready().await.context("映射连接未就绪")?;
        return sender.send_request(outbound).await.context("映射请求");
    }
    let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
        .preserve_header_case(true)
        .handshake::<_, RecordingBody<Incoming>>(TokioIo::new(io))
        .await
        .context("映射连接")?;
    tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    sender.ready().await.context("映射连接未就绪")?;
    sender.send_request(outbound).await.context("映射请求")
}

pub(super) fn is_websocket(req: &Request<Incoming>) -> bool {
    req.headers()
        .get(http::header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.eq_ignore_ascii_case("websocket"))
        .unwrap_or(false)
        || req.method() == Method::CONNECT
}

pub(super) fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

const STATIC_HOP_ALWAYS: [HeaderName; 6] = [
    HeaderName::from_static("proxy-connection"),
    HeaderName::from_static("keep-alive"),
    http::header::TRANSFER_ENCODING,
    http::header::TRAILER,
    http::header::PROXY_AUTHENTICATE,
    http::header::PROXY_AUTHORIZATION,
];

fn is_static_hop(name: &HeaderName, websocket: bool) -> bool {
    STATIC_HOP_ALWAYS.contains(name)
        || name == http::header::TE
        || (!websocket && (name == http::header::CONNECTION || name == http::header::UPGRADE))
}

fn strip_non_trailer_te(headers: &mut HeaderMap) {
    let has_trailers = headers.get_all(http::header::TE).iter().any(|val| {
        val.to_str().is_ok_and(|text| {
            text.split(',')
                .any(|item| item.trim().eq_ignore_ascii_case("trailers"))
        })
    });
    headers.remove(http::header::TE);
    if has_trailers {
        headers.insert(http::header::TE, http::HeaderValue::from_static("trailers"));
    }
}

pub(super) fn strip_hop_by_hop(headers: &mut HeaderMap, websocket: bool) {
    if headers.contains_key(http::header::CONNECTION) {
        let mut stack: [Option<HeaderName>; 8] = [const { None }; 8];
        let mut stack_len = 0usize;
        let mut overflow = Vec::new();
        for value in headers.get_all(http::header::CONNECTION) {
            let Ok(text) = value.to_str() else {
                continue;
            };
            for raw in text.split(',') {
                let Ok(name) = HeaderName::from_bytes(raw.trim().as_bytes()) else {
                    continue;
                };
                if name == http::header::CONNECTION
                    || is_static_hop(&name, websocket)
                    || (websocket
                        && (name == http::header::UPGRADE
                            || name.as_str().starts_with("sec-websocket-")))
                {
                    continue;
                }
                if stack_len < stack.len() {
                    stack[stack_len] = Some(name);
                    stack_len += 1;
                } else {
                    overflow.push(name);
                }
            }
        }
        for name in stack[..stack_len].iter().flatten().chain(overflow.iter()) {
            headers.remove(name);
        }
    }
    for name in &STATIC_HOP_ALWAYS {
        headers.remove(name);
    }
    strip_non_trailer_te(headers);
    if !websocket {
        headers.remove(http::header::CONNECTION);
        headers.remove(http::header::UPGRADE);
    }
}

pub(super) fn absolute_uri(scheme: &str, host: &str, path: &str) -> Result<Uri> {
    let path = if path.is_empty() { "/" } else { path };
    format!("{scheme}://{host}{path}")
        .parse()
        .context("组装上游 URI")
}

pub(super) async fn splice_upgrades(
    client: impl std::future::Future<Output = Result<Upgraded, hyper::Error>>,
    server: impl std::future::Future<Output = Result<Upgraded, hyper::Error>>,
    hub: Arc<Hub>,
    id: u64,
) {
    let (client, server) = tokio::join!(client, server);
    let Ok(client) = client else {
        hub.mark_finished(id);
        return;
    };
    let Ok(server) = server else {
        hub.mark_finished(id);
        return;
    };
    let mut client = TokioIo::new(client);
    let mut server = TokioIo::new(server);
    let _ = copy_with_messages(&mut client, &mut server, &hub, id, &[]).await;
    hub.mark_finished(id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_hop_by_hop_removes_static_and_connection_listed_headers() {
        let mut h = HeaderMap::new();
        h.insert(http::header::HOST, "api.vicanso.dev".parse().unwrap());
        h.insert(
            http::header::CONNECTION,
            "keep-alive, x-custom-hop".parse().unwrap(),
        );
        h.insert(
            HeaderName::from_static("keep-alive"),
            "timeout=5".parse().unwrap(),
        );
        h.insert(
            HeaderName::from_static("x-custom-hop"),
            "secret".parse().unwrap(),
        );
        h.insert(
            HeaderName::from_static("proxy-connection"),
            "keep-alive".parse().unwrap(),
        );
        h.insert(http::header::UPGRADE, "h2c".parse().unwrap());
        strip_hop_by_hop(&mut h, false);
        assert!(h.contains_key(http::header::HOST));
        assert!(!h.contains_key(http::header::CONNECTION));
        assert!(!h.contains_key("keep-alive"));
        assert!(!h.contains_key("x-custom-hop"));
        assert!(!h.contains_key("proxy-connection"));
        assert!(!h.contains_key(http::header::UPGRADE));

        let mut ws = HeaderMap::new();
        ws.insert(
            http::header::CONNECTION,
            "Upgrade, x-ws-hop".parse().unwrap(),
        );
        ws.insert(http::header::UPGRADE, "websocket".parse().unwrap());
        ws.insert(
            HeaderName::from_static("sec-websocket-key"),
            "abc".parse().unwrap(),
        );
        ws.insert(HeaderName::from_static("x-ws-hop"), "drop".parse().unwrap());
        strip_hop_by_hop(&mut ws, true);
        assert!(ws.contains_key(http::header::CONNECTION));
        assert!(ws.contains_key(http::header::UPGRADE));
        assert!(ws.contains_key("sec-websocket-key"));
        assert!(!ws.contains_key("x-ws-hop"));
    }

    #[test]
    fn strip_hop_by_hop_preserves_te_trailers_and_strips_other_te_values() {
        let mut grpc_h = HeaderMap::new();
        grpc_h.insert(http::header::TE, "trailers".parse().unwrap());
        grpc_h.insert(http::header::CONNECTION, "te, keep-alive".parse().unwrap());
        strip_hop_by_hop(&mut grpc_h, false);
        assert_eq!(grpc_h.get(http::header::TE).unwrap(), "trailers");
        assert!(!grpc_h.contains_key(http::header::CONNECTION));

        let mut mixed = HeaderMap::new();
        mixed.insert(http::header::TE, "gzip, Trailers".parse().unwrap());
        strip_hop_by_hop(&mut mixed, false);
        assert_eq!(mixed.get(http::header::TE).unwrap(), "trailers");

        let mut disallowed = HeaderMap::new();
        disallowed.insert(http::header::TE, "deflate".parse().unwrap());
        strip_hop_by_hop(&mut disallowed, false);
        assert!(!disallowed.contains_key(http::header::TE));
    }
}
