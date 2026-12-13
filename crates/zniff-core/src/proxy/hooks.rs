//! Decoupled host extension hooks allowing desktop (`app/`) to plug in
//! loopback process lookup, script/webhook interceptors, inspect cache cleanup,
//! relay timeout synchronization, and desktop local routes without coupling
//! `zniff-core` to UI, QuickJS, or desktop-specific subsystems.

use std::any::Any;
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use anyhow::Result;
use tokio::net::TcpStream;

use super::Hub;
use crate::config::ProxyTimeouts;
use crate::rules::HookSpec;

/// Request payload passed into desktop/extension webhook & script interceptors.
#[derive(Debug, Clone)]
pub struct RequestHookInput<'a> {
    pub flow_id: u64,
    pub specs: &'a [HookSpec],
    pub method: &'a str,
    pub scheme: &'a str,
    pub host: &'a str,
    pub authority: &'a str,
    pub path: &'a str,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

/// Request mutations applied before dialing or forwarding upstream.
#[derive(Debug, Clone)]
pub struct RequestHookMutation {
    pub method: Option<String>,
    pub path: Option<String>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

/// Short-circuit response synthesized directly by a request hook/script.
#[derive(Debug, Clone)]
pub struct SyntheticHookResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Outcome returned by request hooks (`Mutate` or `RespondWith`).
#[derive(Debug, Clone)]
pub enum RequestHookOutcome {
    Mutate(RequestHookMutation),
    RespondWith(SyntheticHookResponse),
}

/// Response payload passed into desktop/extension response hooks & interceptors.
#[derive(Debug, Clone)]
pub struct ResponseHookInput<'a> {
    pub flow_id: u64,
    pub specs: &'a [HookSpec],
    pub method: &'a str,
    pub url: &'a str,
    pub status: u16,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

/// Response mutations applied before streaming back to the client.
#[derive(Debug, Clone)]
pub struct ResponseHookMutation {
    pub status: Option<u16>,
    pub headers: Option<Vec<(String, String)>>,
    pub body: Option<Vec<u8>>,
}

/// Request metadata provided to host local-route dispatchers.
pub struct LocalRouteContext<'a> {
    pub method: &'a str,
    pub target: &'a str,
    pub self_target: bool,
    pub local_addr: Option<SocketAddr>,
    pub start: &'a str,
    pub headers: &'a [(String, String)],
}

/// Result of calling [`ProxyHooks::handle_local_route`].
pub enum LocalRouteDispatch {
    /// Host handled the route and completed the socket response.
    Handled(Result<()>),
    /// Host declined the route; `zniff-core` continues with built-in routes/proxy.
    Pass(TcpStream, Vec<u8>),
}

/// Optional desktop/application extensions injected into [`Hub`].
pub trait ProxyHooks: Send + Sync {
    /// Returns `&self` as [`Any`] so downstream crates can store per-hub state.
    fn as_any(&self) -> &(dyn Any + Send + Sync);

    /// Attributes a loopback source port to a local process name, if supported.
    fn resolve_local_process(&self, _port: u16) -> Option<String> {
        None
    }

    /// Returns whether request-phase script/extension interceptors match `(host, path)`.
    fn has_request_interceptors(&self, _host: &str, _path: &str) -> bool {
        false
    }

    /// Returns whether response-phase script/extension interceptors match `(host, path)`.
    fn has_response_interceptors(&self, _host: &str, _path: &str) -> bool {
        false
    }

    /// Executes request-phase webhooks and script interceptors.
    fn run_request_hooks<'a>(
        &'a self,
        _hub: &'a Arc<Hub>,
        _input: RequestHookInput<'a>,
    ) -> Pin<Box<dyn Future<Output = Option<RequestHookOutcome>> + Send + 'a>> {
        Box::pin(std::future::ready(None))
    }

    /// Executes response-phase webhooks and script interceptors.
    fn run_response_hooks<'a>(
        &'a self,
        _hub: &'a Hub,
        _input: ResponseHookInput<'a>,
    ) -> Pin<Box<dyn Future<Output = Option<ResponseHookMutation>> + Send + 'a>> {
        Box::pin(std::future::ready(None))
    }

    /// Intercepts host-specific local proxy routes (`/mcp`, `/s/...`, rich `/zniff`) before built-ins.
    fn handle_local_route<'a>(
        &'a self,
        _hub: &'a Arc<Hub>,
        socket: TcpStream,
        rest: Vec<u8>,
        _ctx: LocalRouteContext<'a>,
    ) -> Pin<Box<dyn Future<Output = LocalRouteDispatch> + Send + 'a>> {
        Box::pin(std::future::ready(LocalRouteDispatch::Pass(socket, rest)))
    }

    /// Synchronizes timeout changes (e.g. `relay_secs`) to external subsystems.
    fn on_timeouts_changed(&self, _timeouts: ProxyTimeouts) {}

    /// Notifies host caches (such as script inspect cache) when session flows clear.
    fn on_session_cleared(&self, _ca_dir: &Path) {}
}

/// Splits `url` into `(host, path_and_query)` for hook matching.
pub fn split_url_host_path(url: &str) -> (String, String) {
    let rest = url.split_once("://").map(|(_, after)| after).unwrap_or(url);
    match rest.find(['/', '?']) {
        Some(idx) => {
            let auth = &rest[..idx];
            let host = auth
                .strip_prefix('[')
                .and_then(|s| s.split_once(']'))
                .map(|(h, _)| h)
                .unwrap_or_else(|| auth.split(':').next().unwrap_or(auth));
            (host.to_string(), rest[idx..].to_string())
        }
        None => {
            let host = rest.split(':').next().unwrap_or(rest);
            (host.to_string(), "/".to_string())
        }
    }
}
