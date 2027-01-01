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

pub(super) enum StepOutcome {
    Continue,
    Done,
}

pub(super) struct PlainHttpFlow<'a> {
    pub(super) id: u64,
    pub(super) head: &'a Head,
    pub(super) hub: Arc<Hub>,
    pub(super) method: String,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) path: String,
    pub(super) scheme: &'static str,
    pub(super) dial_override: Option<(String, u16)>,
    pub(super) resolved_upstream: Option<Upstream>,
    pub(super) force_close_client: bool,
    pub(super) body_override: Option<Vec<u8>>,
    pub(super) request_taken: bool,
    pub(super) request_recorded: bool,
    pub(super) request_overflowed: bool,
    pub(super) break_overrode_body: bool,
    pub(super) strip_request_encoding: bool,
    pub(super) has_expect: bool,
    pub(super) websocket: bool,
    pub(super) flow_now_ms: u64,
    pub(super) req_encoding_header: Option<String>,
    pub(super) headers_owned: Option<Vec<(String, String)>>,
    pub(super) plan: rules::Effect,
    pub(super) break_response: Option<rules::BreakCondition>,
}

impl<'a> PlainHttpFlow<'a> {
    fn new(
        id: u64,
        head: &'a Head,
        hub: Arc<Hub>,
        req: PlainHttpReq,
        headers_owned: Option<Vec<(String, String)>>,
    ) -> Self {
        let websocket = header_is_websocket(headers_owned.as_deref().unwrap_or(&head.headers));
        let has_expect = header_has_expect_100_continue(&head.headers);
        let req_encoding_header = header_value(&head.headers, "content-encoding");
        Self {
            id,
            head,
            hub,
            method: req.method,
            host: req.host,
            port: req.port,
            path: req.path,
            scheme: req.opts.initial_scheme,
            dial_override: req.opts.dial_override,
            resolved_upstream: None,
            force_close_client: req.opts.force_close_client,
            body_override: None,
            request_taken: false,
            request_recorded: false,
            request_overflowed: false,
            break_overrode_body: false,
            strip_request_encoding: false,
            has_expect,
            websocket,
            flow_now_ms: crate::rule_vars::VarContext::current_ms(),
            req_encoding_header,
            headers_owned,
            plan: rules::Effect::default(),
            break_response: None,
        }
    }

    pub(super) fn decoded_request_body(&self) -> Vec<u8> {
        current_decoded_request_body(
            &self.hub,
            self.id,
            self.body_override.as_deref(),
            self.break_overrode_body || self.strip_request_encoding,
            self.req_encoding_header.as_deref(),
        )
    }

    pub(super) fn current_url(&self) -> String {
        let authority = display_authority(&self.host, self.port, self.scheme);
        format!("{}://{authority}{}", self.scheme, self.path)
    }

    pub(super) fn retarget_flow(&self) {
        self.hub.retarget(
            self.id,
            self.host.clone(),
            self.path.clone(),
            self.current_url(),
        );
    }
}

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
    headers_owned: Option<Vec<(String, String)>>,
) -> Result<()> {
    let mut flow = PlainHttpFlow::new(id, head, hub, req, headers_owned);
    prepare_plain_http_plan(&mut client, &mut flow).await?;
    if matches!(
        handle_plain_http_action(&mut client, &mut flow).await?,
        StepOutcome::Done
    ) {
        return Ok(());
    }
    if matches!(
        apply_plain_request_rewrites_and_hooks(&mut client, &mut flow).await?,
        StepOutcome::Done
    ) {
        return Ok(());
    }
    if flow.scheme == "https" {
        return forward_plain_https(&mut client, &mut flow).await;
    }
    forward_plain_http1(&mut client, &mut flow).await
}
