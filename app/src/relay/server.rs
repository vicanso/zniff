use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{
    MAX_BODY, MAX_TTL, RelayStatus, SLOT_CAP, bearer_ok, header_end, io_timeout,
    normalize_relay_prefix, wait_shutdown,
};
use crate::proxy::Hub;

const VIEW_DENY_DELAY: Duration = Duration::from_millis(300);
const VIEW_CHALLENGE: &str = "WWW-Authenticate: Basic realm=\"zniff relay\", charset=\"UTF-8\"\r\n";

pub struct Relay {
    addr: SocketAddr,
    shutdown: tokio::sync::watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Relay {
    #[cfg(test)]
    pub fn start(bind: SocketAddr, token: &str) -> std::io::Result<Self> {
        Self::start_with_view_auth(bind, token, "")
    }

    /// Same as [`Relay::start`], but `GET`/`HEAD` need HTTP Basic `view_auth`
    /// when it is not empty. Uploads and deletes still use the bearer token.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_with_view_auth(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
    ) -> std::io::Result<Self> {
        Self::start_with_options(bind, token, view_auth, "")
    }

    /// Starts the relay listener with optional viewer Basic auth and URL subpath prefix.
    pub fn start_with_options(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
    ) -> std::io::Result<Self> {
        Self::start_inner(bind, token, view_auth, prefix, None)
    }

    /// Starts the relay listener with an attached mobile sync target (`/sync/*` authenticated
    /// exclusively by paired `device_token`, isolated from `relay_token` and `view_auth`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start_with_mobile_sync(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
        hub: Arc<Hub>,
        sync: Arc<crate::mobile_sync::MobileSyncManager>,
    ) -> std::io::Result<Self> {
        Self::start_inner(bind, token, view_auth, prefix, Some((hub, sync)))
    }

    fn start_inner(
        bind: SocketAddr,
        token: &str,
        view_auth: &str,
        prefix: &str,
        sync_target: Option<(Arc<Hub>, Arc<crate::mobile_sync::MobileSyncManager>)>,
    ) -> std::io::Result<Self> {
        let prefix = normalize_relay_prefix(prefix, "--relay-prefix")
            .map_err(|msg| std::io::Error::new(std::io::ErrorKind::InvalidInput, msg))?;
        let view_auth = view_auth.to_string();
        let listener = std::net::TcpListener::bind(bind)?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let (shutdown, mut shutdown_rx) = tokio::sync::watch::channel(false);
        let token = token.to_string();
        let thread = std::thread::Builder::new()
            .name("zniff-relay".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        log::error!("relay runtime: {err}");
                        return;
                    }
                };
                runtime.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(listener) {
                        Ok(listener) => listener,
                        Err(err) => {
                            log::error!("relay listen: {err}");
                            return;
                        }
                    };
                    let state = Arc::new(Mutex::new(State {
                        token,
                        view_auth,
                        prefix,
                        slots: HashMap::new(),
                        sync_target,
                    }));
                    loop {
                        if *shutdown_rx.borrow_and_update() {
                            break;
                        }
                        tokio::select! {
                            _ = wait_shutdown(&mut shutdown_rx) => break,
                            accepted = listener.accept() => {
                                match accepted {
                                    Ok((socket, _)) => {
                                        let state = Arc::clone(&state);
                                        tokio::spawn(async move {
                                            if let Err(err) = serve_one(socket, state).await {
                                                log::debug!("relay connection: {err}");
                                            }
                                        });
                                    }
                                    Err(err) => {
                                        log::debug!("relay accept: {err}");
                                        tokio::time::sleep(Duration::from_millis(20)).await;
                                    }
                                }
                            }
                        }
                    }
                });
            })?;
        Ok(Self {
            addr,
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct State {
    token: String,
    /// `user:pass` viewers must send as HTTP Basic. Empty leaves pages open.
    view_auth: String,
    prefix: String,
    slots: HashMap<String, Slot>,
    sync_target: Option<(Arc<Hub>, Arc<crate::mobile_sync::MobileSyncManager>)>,
}

struct Slot {
    flows: Arc<[u8]>,
    flows_gzip: Option<Arc<[u8]>>,
    bodies: HashMap<u64, Vec<u8>>,
    expires: SystemTime,
}

pub(super) struct Head {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

pub(super) enum ReplyBody {
    Owned(Vec<u8>),
    Shared(Arc<[u8]>),
}

impl ReplyBody {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }

    fn len(&self) -> usize {
        self.as_slice().len()
    }
}

pub(super) struct Reply {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    encoding: Option<&'static str>,
    /// Adds `WWW-Authenticate: Basic` so the browser shows its sign-in box.
    challenge: bool,
    body: ReplyBody,
}

impl From<Vec<u8>> for ReplyBody {
    fn from(value: Vec<u8>) -> Self {
        Self::Owned(value)
    }
}

impl From<Arc<[u8]>> for ReplyBody {
    fn from(value: Arc<[u8]>) -> Self {
        Self::Shared(value)
    }
}

async fn serve_one(mut socket: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut pending = Vec::new();
    loop {
        let (head_bytes, rest) = match read_header(&mut socket, &mut pending).await {
            Ok(pair) => pair,
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(err) => return Err(err),
        };
        pending = rest;
        let (is_head, keep_alive, reply) = match parse_head(&head_bytes) {
            Ok(head) => {
                let wants_ka = wants_keep_alive(&head);
                let is_head = head.method.eq_ignore_ascii_case("HEAD");
                let taken = std::mem::take(&mut pending);
                let (reply, leftover) = dispatch(&mut socket, &head, taken, &state).await;
                pending = leftover;
                (is_head, wants_ka && reply.status < 400, reply)
            }
            Err(_) => (false, false, plain(400, "Bad Request", "bad request")),
        };
        let head_out = encode_head(&reply, keep_alive);
        if tokio::time::timeout(io_timeout(), socket.write_all(&head_out))
            .await
            .is_err()
        {
            return Ok(());
        }
        if !is_head
            && !reply.body.as_slice().is_empty()
            && tokio::time::timeout(io_timeout(), socket.write_all(reply.body.as_slice()))
                .await
                .is_err()
        {
            return Ok(());
        }
        if !keep_alive {
            return Ok(());
        }
    }
}

fn wants_keep_alive(head: &Head) -> bool {
    header(head, "connection").is_some_and(|val| {
        val.split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("keep-alive"))
    })
}

async fn dispatch(
    socket: &mut TcpStream,
    head: &Head,
    mut rest: Vec<u8>,
    state: &Mutex<State>,
) -> (Reply, Vec<u8>) {
    if head.method.eq_ignore_ascii_case("CONNECT") || head.target.contains("://") {
        return (plain(403, "Forbidden", "relay does not proxy"), rest);
    }
    let prefix = lock(state).prefix.clone();
    let path = head.target.split('?').next().unwrap_or("/");
    if (path == "/health" || (!prefix.is_empty() && path == format!("{prefix}/health")))
        && (head.method.eq_ignore_ascii_case("GET") || head.method.eq_ignore_ascii_case("HEAD"))
    {
        return (plain(200, "OK", "ok"), rest);
    }
    let effective_target: std::borrow::Cow<'_, str> = if prefix.is_empty() {
        std::borrow::Cow::Borrowed(head.target.as_str())
    } else if let Some(stripped) = head.target.strip_prefix(&prefix)
        && stripped.starts_with('/')
    {
        std::borrow::Cow::Borrowed(stripped)
    } else {
        return (plain(404, "Not Found", "not found"), rest);
    };
    let effective_path = effective_target.split('?').next().unwrap_or("/");
    if matches!(effective_path, "/sync/flows" | "/sync/body" | "/sync/rules") {
        let reply = dispatch_mobile_sync(socket, head, &mut rest, state, effective_path).await;
        return (reply, rest);
    }
    if let Some(id) = parse_ndjson_share_id(effective_path)
        && (head.method.eq_ignore_ascii_case("PUT") || head.method.eq_ignore_ascii_case("POST"))
    {
        let body = match read_upload(socket, head, &mut rest).await {
            Ok(body) => body,
            Err(reply) => return (reply, rest),
        };
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        return (put_flows_ndjson(state, id, &body), rest);
    }
    let Some((id, kind)) = crate::share::parse_share_path(&effective_target) else {
        return (plain(404, "Not Found", "not found"), rest);
    };
    let zh = crate::share::prefers_zh(header(head, "accept-language"));
    let method = head.method.as_str();
    if method.eq_ignore_ascii_case("PUT") {
        let body = match read_upload(socket, head, &mut rest).await {
            Ok(body) => body,
            Err(reply) => return (reply, rest),
        };
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Data { .. } => put_flows(state, id, &body),
            crate::share::SharePath::FlowBody(flow_id) => put_body(state, id, flow_id, &body),
            crate::share::SharePath::Page => plain(405, "Method Not Allowed", "upload flows.json"),
        };
        return (reply, rest);
    }
    if method.eq_ignore_ascii_case("DELETE") {
        if !authorized(state, head) {
            return (plain(401, "Unauthorized", "unauthorized"), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Page => {
                let mut state = lock(state);
                state.slots.remove(&id);
                plain(204, "No Content", "")
            }
            _ => plain(405, "Method Not Allowed", "delete the share url"),
        };
        return (reply, rest);
    }
    if method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD") {
        if !viewer_authorized(state, head) {
            tokio::time::sleep(VIEW_DENY_DELAY).await;
            return (view_challenge(), rest);
        }
        let reply = match kind {
            crate::share::SharePath::Page => get_page(state, &id, zh),
            crate::share::SharePath::Data { .. } => {
                get_flows(state, &id, zh, header(head, "accept-encoding"))
            }
            crate::share::SharePath::FlowBody(flow_id) => get_body(state, &id, flow_id),
        };
        return (reply, rest);
    }
    (plain(405, "Method Not Allowed", "method not allowed"), rest)
}

fn parse_ndjson_share_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/s/")?;
    let id = rest.strip_suffix("/flows.ndjson")?;
    crate::share::valid_id(id).then(|| id.to_string())
}

fn json_sync_reply(status: u16, reason: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        status,
        reason,
        content_type: "application/json; charset=utf-8",
        encoding: None,
        challenge: false,
        body: body.into(),
    }
}

async fn dispatch_mobile_sync(
    socket: &mut TcpStream,
    head: &Head,
    rest: &mut Vec<u8>,
    state: &Mutex<State>,
    path: &str,
) -> Reply {
    let Some((hub, sync)) = lock(state).sync_target.clone() else {
        return plain(404, "Not Found", "sync not enabled");
    };
    let auth = header(head, "authorization").map(ToOwned::to_owned);
    let method = head.method.as_str();
    match (path, method.to_ascii_uppercase().as_str()) {
        ("/sync/body", "GET" | "HEAD") => {
            let (s, r, b) =
                crate::mobile_sync_bridge::handle_sync_body_get_http(&sync, auth.as_deref());
            json_sync_reply(s, r, b)
        }
        ("/sync/rules", "GET" | "HEAD") => {
            let (s, r, b) =
                crate::mobile_sync_bridge::handle_sync_rules_get_http(&hub, &sync, auth.as_deref());
            json_sync_reply(s, r, b)
        }
        ("/sync/flows", "POST" | "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_flows_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        ("/sync/body", "POST" | "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_body_post_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        ("/sync/rules", "PUT") => {
            let Some(device) = sync.authenticate_bearer(auth.as_deref()) else {
                return json_sync_reply(
                    401,
                    "Unauthorized",
                    br#"{"ok":false,"error":"unauthorized device token"}"#.to_vec(),
                );
            };
            let body = match read_upload(socket, head, rest).await {
                Ok(b) => b,
                Err(reply) => return reply,
            };
            let (s, r, b) = crate::mobile_sync_bridge::handle_sync_rules_put_with_device(
                &hub, &sync, &device, &body,
            );
            json_sync_reply(s, r, b)
        }
        _ => json_sync_reply(
            405,
            "Method Not Allowed",
            br#"{"ok":false,"error":"method not allowed"}"#.to_vec(),
        ),
    }
}

fn put_flows_ndjson(state: &Mutex<State>, id: String, body: &[u8]) -> Reply {
    let batch = match crate::mobile_sync::parse_sync_flow_batch(body) {
        Ok(b) => b,
        Err(err) => return plain(err.status, err.reason, &err.message),
    };
    let now = SystemTime::now();
    let expires = now + Duration::from_secs(3600);
    let exp_secs = expires
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut state = lock(state);
    gc(&mut state.slots, now);
    if !state.slots.contains_key(&id) && state.slots.len() >= SLOT_CAP {
        return plain(429, "Too Many Requests", "too many shares");
    }
    let mut doc: serde_json::Value = state
        .slots
        .get(&id)
        .and_then(|s| serde_json::from_slice(&s.flows).ok())
        .unwrap_or_else(|| {
            serde_json::json!({
                "expires": exp_secs,
                "filter": "",
                "omitted": 0,
                "rev": 0,
                "incremental": true,
                "ids": [],
                "flows": []
            })
        });
    let next_rev = doc.get("rev").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    let mut existing: Vec<serde_json::Value> = doc
        .get("flows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if batch.reset {
        existing.clear();
    }
    for delta in batch.flows {
        let entry = serde_json::to_value(&delta).unwrap_or(serde_json::Value::Null);
        if let Some(slot) = existing
            .iter_mut()
            .find(|item| item.get("id").and_then(|v| v.as_u64()) == Some(delta.id))
        {
            *slot = entry;
        } else {
            existing.push(entry);
        }
    }
    if existing.len() > crate::share::FLOW_CAP {
        let drop_n = existing.len() - crate::share::FLOW_CAP;
        existing.drain(..drop_n);
    }
    let ids: Vec<u64> = existing
        .iter()
        .filter_map(|item| item.get("id").and_then(|v| v.as_u64()))
        .collect();
    if let Some(obj) = doc.as_object_mut() {
        obj.insert("expires".into(), serde_json::Value::from(exp_secs));
        obj.insert("rev".into(), serde_json::Value::from(next_rev));
        obj.insert("incremental".into(), serde_json::Value::Bool(true));
        obj.insert("ids".into(), serde_json::Value::from(ids));
        obj.insert("flows".into(), serde_json::Value::Array(existing));
    }
    let bytes: Arc<[u8]> = Arc::from(serde_json::to_vec(&doc).unwrap_or_default());
    match state.slots.get_mut(&id) {
        Some(slot) => {
            slot.flows = bytes;
            slot.flows_gzip = None;
            slot.expires = expires;
        }
        None => {
            state.slots.insert(
                id,
                Slot {
                    flows: bytes,
                    flows_gzip: None,
                    bodies: HashMap::new(),
                    expires,
                },
            );
        }
    }
    plain(204, "No Content", "")
}

pub(super) async fn read_upload(
    socket: &mut TcpStream,
    head: &Head,
    rest: &mut Vec<u8>,
) -> Result<Vec<u8>, Reply> {
    if header(head, "transfer-encoding").is_some_and(|value| {
        value
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
    }) {
        return Err(plain(
            411,
            "Length Required",
            "chunked bodies are not accepted",
        ));
    }
    let Some(raw_len) = header(head, "content-length") else {
        return Err(plain(411, "Length Required", "content-length required"));
    };
    let len: usize = match raw_len.parse() {
        Ok(len) => len,
        Err(_) => return Err(plain(400, "Bad Request", "bad content-length")),
    };
    if len > MAX_BODY {
        return Err(plain(413, "Content Too Large", "body is too large"));
    }
    let mut body = Vec::with_capacity(len);
    let take = rest.len().min(len);
    body.extend_from_slice(&rest[..take]);
    rest.drain(..take);
    while body.len() < len {
        let mut buf = [0_u8; 8192];
        let read = match tokio::time::timeout(io_timeout(), socket.read(&mut buf)).await {
            Ok(Ok(0)) => return Err(plain(400, "Bad Request", "body ended early")),
            Ok(Ok(count)) => count,
            Ok(Err(_)) | Err(_) => return Err(plain(400, "Bad Request", "body read failed")),
        };
        let need = len - body.len();
        let consumed = read.min(need);
        body.extend_from_slice(&buf[..consumed]);
        if read > consumed {
            rest.extend_from_slice(&buf[consumed..read]);
        }
    }
    Ok(body)
}

fn put_flows(state: &Mutex<State>, id: String, body: &[u8]) -> Reply {
    let now = SystemTime::now();
    let (bytes, expires) = match prepare_flows(body, now) {
        Ok(pair) => pair,
        Err(status) => return plain(status.status, status.reason, status.message),
    };
    let bytes: Arc<[u8]> = Arc::from(bytes);
    let mut state = lock(state);
    gc(&mut state.slots, now);
    if !state.slots.contains_key(&id) && state.slots.len() >= SLOT_CAP {
        return plain(429, "Too Many Requests", "too many shares");
    }
    match state.slots.get_mut(&id) {
        Some(slot) => {
            slot.flows = bytes;
            slot.flows_gzip = None;
            slot.expires = expires;
        }
        None => {
            state.slots.insert(
                id,
                Slot {
                    flows: bytes,
                    flows_gzip: None,
                    bodies: HashMap::new(),
                    expires,
                },
            );
        }
    }
    plain(204, "No Content", "")
}

fn put_body(state: &Mutex<State>, id: String, flow_id: u64, body: &[u8]) -> Reply {
    if body.is_empty() || body.len() > MAX_BODY {
        return plain(413, "Content Too Large", "body is too large");
    }
    if serde_json::from_slice::<serde_json::Value>(body).is_err() {
        return plain(400, "Bad Request", "flow body must be JSON");
    }
    let now = SystemTime::now();
    let mut state = lock(state);
    gc(&mut state.slots, now);
    let Some(slot) = state.slots.get_mut(&id) else {
        return plain(409, "Conflict", "upload flows.json first");
    };
    slot.bodies.insert(flow_id, body.to_vec());
    plain(204, "No Content", "")
}

fn get_page(state: &Mutex<State>, id: &str, zh: bool) -> Reply {
    let now = SystemTime::now();
    let (flows, prefix) = {
        let mut state = lock(state);
        gc(&mut state.slots, now);
        let Some(slot) = state.slots.get(id) else {
            return expired(zh);
        };
        (Arc::clone(&slot.flows), state.prefix.clone())
    };
    let json = String::from_utf8_lossy(&flows);
    let live = format!("{}/s/{id}/flows.json", prefix);
    let html = crate::share::page(&json, &live, zh);
    Reply {
        status: 200,
        reason: "OK",
        content_type: "text/html; charset=utf-8",
        encoding: None,
        challenge: false,
        body: html.into_bytes().into(),
    }
}

fn get_flows(state: &Mutex<State>, id: &str, zh: bool, accept_encoding: Option<&str>) -> Reply {
    let now = SystemTime::now();
    let wants_gzip = accepts_gzip(accept_encoding);
    let (bytes, cached_gzip) = {
        let mut state = lock(state);
        gc(&mut state.slots, now);
        match state.slots.get(id) {
            Some(slot) => (
                Arc::clone(&slot.flows),
                if wants_gzip {
                    slot.flows_gzip.as_ref().map(Arc::clone)
                } else {
                    None
                },
            ),
            None => return expired(zh),
        }
    };
    if let Some(packed) = cached_gzip {
        return Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: Some("gzip"),
            challenge: false,
            body: packed.into(),
        };
    }
    if wants_gzip && let Some(packed) = gzip_bytes(&bytes) {
        let packed: Arc<[u8]> = Arc::from(packed);
        let mut state = lock(state);
        if let Some(slot) = state.slots.get_mut(id)
            && Arc::ptr_eq(&slot.flows, &bytes)
        {
            slot.flows_gzip = Some(Arc::clone(&packed));
        }
        return Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: Some("gzip"),
            challenge: false,
            body: packed.into(),
        };
    }
    Reply {
        status: 200,
        reason: "OK",
        content_type: "application/json; charset=utf-8",
        encoding: None,
        challenge: false,
        body: bytes.into(),
    }
}

fn get_body(state: &Mutex<State>, id: &str, flow_id: u64) -> Reply {
    let now = SystemTime::now();
    let mut state = lock(state);
    gc(&mut state.slots, now);
    let body = state
        .slots
        .get(id)
        .and_then(|slot| slot.bodies.get(&flow_id))
        .cloned();
    match body {
        Some(body) => Reply {
            status: 200,
            reason: "OK",
            content_type: "application/json; charset=utf-8",
            encoding: None,
            challenge: false,
            body: body.into(),
        },
        None => Reply {
            status: 404,
            reason: "Not Found",
            content_type: "application/json; charset=utf-8",
            encoding: None,
            challenge: false,
            body: b"{}".to_vec().into(),
        },
    }
}

pub(crate) fn prepare_flows(
    body: &[u8],
    now: SystemTime,
) -> Result<(Vec<u8>, SystemTime), RelayStatus> {
    if body.len() > MAX_BODY {
        return Err(reject(413, "Content Too Large", "body is too large"));
    }
    let mut value: serde_json::Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => {
            return Err(reject(
                400,
                "Bad Request",
                "flows.json must be a JSON object",
            ));
        }
    };
    let Some(obj) = value.as_object_mut() else {
        return Err(reject(
            400,
            "Bad Request",
            "flows.json must be a JSON object",
        ));
    };
    obj.insert("incremental".to_string(), serde_json::Value::Bool(false));
    let expires = obj
        .get("expires")
        .and_then(|item| item.as_u64())
        .unwrap_or(0);
    let Some(when) = slot_deadline(expires, now) else {
        return Err(reject(400, "Bad Request", "share is already expired"));
    };
    let secs = when
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    obj.insert("expires".to_string(), serde_json::Value::from(secs));
    match serde_json::to_vec(&value) {
        Ok(bytes) => Ok((bytes, when)),
        Err(_) => Err(reject(
            400,
            "Bad Request",
            "flows.json must be a JSON object",
        )),
    }
}

fn reject(status: u16, reason: &'static str, message: &'static str) -> RelayStatus {
    RelayStatus {
        status,
        reason,
        message,
    }
}

pub(crate) fn slot_deadline(expires_secs: u64, now: SystemTime) -> Option<SystemTime> {
    if expires_secs == 0 {
        return None;
    }
    let when = UNIX_EPOCH + Duration::from_secs(expires_secs);
    let cap = now + MAX_TTL;
    let when = if when > cap { cap } else { when };
    if when <= now { None } else { Some(when) }
}

fn gc(slots: &mut HashMap<String, Slot>, now: SystemTime) {
    slots.retain(|_, slot| now < slot.expires);
}

fn authorized(state: &Mutex<State>, head: &Head) -> bool {
    let expected = lock(state).token.clone();
    bearer_ok(&expected, header(head, "authorization"))
}

/// Open when no viewer credential is set. Otherwise the request must carry
/// `Authorization: Basic` for exactly that `user:pass`.
fn viewer_authorized(state: &Mutex<State>, head: &Head) -> bool {
    let expected = lock(state).view_auth.clone();
    if expected.is_empty() {
        return true;
    }
    head.headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .any(|(_, value)| crate::proxy::verify_basic_auth(&expected, value))
}

fn view_challenge() -> Reply {
    Reply {
        status: 401,
        reason: "Unauthorized",
        content_type: "text/plain; charset=utf-8",
        encoding: None,
        challenge: true,
        body: b"authentication required".to_vec().into(),
    }
}

fn expired(zh: bool) -> Reply {
    Reply {
        status: 404,
        reason: "Not Found",
        content_type: "text/html; charset=utf-8",
        encoding: None,
        challenge: false,
        body: crate::share::expired_page(zh).into_bytes().into(),
    }
}

fn plain(status: u16, reason: &'static str, message: &str) -> Reply {
    Reply {
        status,
        reason,
        content_type: "text/plain; charset=utf-8",
        encoding: None,
        challenge: false,
        body: message.as_bytes().to_vec().into(),
    }
}

fn encode_head(reply: &Reply, keep_alive: bool) -> Vec<u8> {
    let encoding = match reply.encoding {
        Some(value) => format!("Content-Encoding: {value}\r\n"),
        None => String::new(),
    };
    let challenge = if reply.challenge { VIEW_CHALLENGE } else { "" };
    let conn = if keep_alive { "keep-alive" } else { "close" };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{encoding}{challenge}Content-Length: {len}\r\nConnection: {conn}\r\nCache-Control: no-store\r\n\r\n",
        status = reply.status,
        reason = reply.reason,
        content_type = reply.content_type,
        len = reply.body.len(),
    )
    .into_bytes()
}

fn header<'a>(head: &'a Head, name: &str) -> Option<&'a str> {
    head.headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

pub(super) fn parse_head(bytes: &[u8]) -> Result<Head, ()> {
    let text = std::str::from_utf8(bytes).map_err(|_| ())?;
    let mut lines = text.split("\r\n");
    let start = lines.next().unwrap_or("").trim();
    if start.is_empty() {
        return Err(());
    }
    let mut parts = start.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    if method.is_empty() {
        return Err(());
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(Head {
        method,
        target,
        headers,
    })
}

pub(super) async fn read_header(
    socket: &mut TcpStream,
    pending: &mut Vec<u8>,
) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut buf = std::mem::take(pending);
    let mut tmp = [0_u8; 2048];
    loop {
        if let Some(end) = header_end(&buf) {
            let rest = buf.split_off(end);
            return Ok((buf, rest));
        }
        if buf.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "header too large",
            ));
        }
        let count = tokio::time::timeout(io_timeout(), socket.read(&mut tmp))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "header timeout"))??;
        if count == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "header ended",
            ));
        }
        buf.extend_from_slice(&tmp[..count]);
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|err| err.into_inner())
}

fn accepts_gzip(header: Option<&str>) -> bool {
    let Some(header) = header else {
        return false;
    };
    for part in header.split(',') {
        let mut bits = part.split(';');
        let coding = bits.next().unwrap_or("").trim();
        if !coding.eq_ignore_ascii_case("gzip") {
            continue;
        }
        let mut quality = 1.0_f32;
        for param in bits {
            let Some(value) = param.trim().strip_prefix("q=").or_else(|| {
                let trimmed = param.trim();
                trimmed
                    .get(..2)
                    .filter(|prefix| prefix.eq_ignore_ascii_case("q="))
                    .map(|_| &trimmed[2..])
            }) else {
                continue;
            };
            quality = value.trim().parse().unwrap_or(0.0);
        }
        return quality > 0.0;
    }
    false
}

fn gzip_bytes(body: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(body).ok()?;
    encoder.finish().ok()
}
