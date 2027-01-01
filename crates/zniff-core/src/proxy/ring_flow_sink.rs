//! `FlowSink` adapter forwarding proxy flow events into a cross-process `RingLogSink`.

use std::sync::Arc;

use super::FlowSink;
use crate::ring_log::{RingFlowCreated, RingFlowUpdate, RingLogSink, RingResponseHead};
use crate::session::{ConnInfo, Direction, FlowDraft, Protocol, RuleHit};

/// Bridge adapting [`RingLogSink`] to [`FlowSink`] for low-memory VPN extensions.
#[allow(dead_code)]
pub struct RingLogFlowSink {
    ring: Arc<RingLogSink>,
    body_cap: usize,
}

#[allow(dead_code)]
impl RingLogFlowSink {
    /// Creates an adapter writing flow events to `ring`.
    pub fn new(ring: Arc<RingLogSink>) -> Self {
        let body_cap = ring.config().max_body_bytes;
        Self { ring, body_cap }
    }

    /// Creates an adapter overriding the body capture cap per direction.
    pub fn with_body_cap(ring: Arc<RingLogSink>, body_cap: usize) -> Self {
        Self { ring, body_cap }
    }

    /// Returns the underlying ring log sink.
    pub fn ring(&self) -> &Arc<RingLogSink> {
        &self.ring
    }

    fn emit_update(&self, id: u64, update: RingFlowUpdate) {
        if let Err(err) = self.ring.append_flow_updated(id, &update) {
            log::debug!("ring_log update({id}) failed: {err:#}");
        }
    }
}

impl FlowSink for RingLogFlowSink {
    fn open(&self, draft: FlowDraft, client_ip: Option<&str>) -> u64 {
        let created = RingFlowCreated::from_draft(draft, client_ip, crate::clock::now());
        match self.ring.append_flow_created(None, &created) {
            Ok(id) => id,
            Err(err) => {
                log::debug!("ring_log open failed: {err:#}");
                0
            }
        }
    }

    fn set_client_ip(&self, id: u64, client_ip: &str) {
        self.emit_update(
            id,
            RingFlowUpdate {
                client_ip: Some(client_ip.to_string()),
                ..Default::default()
            },
        );
    }

    fn set_conn_info(&self, id: u64, conn_info: ConnInfo) {
        self.emit_update(
            id,
            RingFlowUpdate {
                conn_info: Some(conn_info),
                ..Default::default()
            },
        );
    }

    fn set_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        protocol: Option<Protocol>,
    ) {
        self.emit_update(
            id,
            RingFlowUpdate {
                response: Some(RingResponseHead {
                    status,
                    response_at: crate::clock::now(),
                    headers,
                    protocol,
                }),
                ..Default::default()
            },
        );
    }

    fn clear_response(&self, id: u64) {
        self.emit_update(
            id,
            RingFlowUpdate {
                clear_response: true,
                ..Default::default()
            },
        );
    }

    fn set_response_trailers(&self, id: u64, trailers: Vec<(String, String)>) {
        self.emit_update(
            id,
            RingFlowUpdate {
                response_trailers: Some(trailers),
                ..Default::default()
            },
        );
    }

    fn set_error(&self, id: u64, error: &str) {
        self.emit_update(
            id,
            RingFlowUpdate {
                error: Some((error.to_string(), Some(crate::clock::now()))),
                ..Default::default()
            },
        );
    }

    fn set_error_if_unset(&self, id: u64, error: &str) -> bool {
        match self.ring.set_error_if_unset(id, error, crate::clock::now()) {
            Ok(set) => set,
            Err(err) => {
                log::debug!("ring_log set_error_if_unset({id}) failed: {err:#}");
                false
            }
        }
    }

    fn set_tunnel_notice(&self, id: u64, notice: &str) {
        self.emit_update(
            id,
            RingFlowUpdate {
                error: Some((notice.to_string(), None)),
                ..Default::default()
            },
        );
    }

    fn record_chunk(
        &self,
        id: u64,
        direction: Direction,
        wire: u64,
        decoded: &[u8],
        encoding_error: Option<&str>,
    ) {
        if (wire > 0 || !decoded.is_empty())
            && let Err(err) =
                self.ring
                    .append_body_chunk(id, direction, wire, decoded, self.body_cap, true)
        {
            log::debug!("ring_log body_chunk({id}) failed: {err:#}");
        }
        if let Some(error) = encoding_error {
            self.emit_update(
                id,
                RingFlowUpdate {
                    encoding_error: Some((direction, error.to_string())),
                    ..Default::default()
                },
            );
        }
    }

    fn record_tunnel_chunk(&self, id: u64, direction: Direction, data: &[u8], sample_cap: usize) {
        let cap = sample_cap.min(self.body_cap);
        let sample = if cap > 0 {
            &data[..data.len().min(cap)]
        } else {
            &[]
        };
        if let Err(err) =
            self.ring
                .append_body_chunk(id, direction, data.len() as u64, sample, cap, false)
        {
            log::debug!("ring_log tunnel_chunk({id}) failed: {err:#}");
        }
    }

    fn mark_finished(&self, id: u64) {
        self.emit_update(
            id,
            RingFlowUpdate {
                finished_at: Some(crate::clock::now()),
                ..Default::default()
            },
        );
    }

    fn set_protocol(&self, id: u64, protocol: Protocol) {
        self.emit_update(
            id,
            RingFlowUpdate {
                protocol: Some(protocol),
                ..Default::default()
            },
        );
    }

    fn set_method(&self, id: u64, method: &str) -> bool {
        let trimmed = method.trim().to_ascii_uppercase();
        if trimmed.is_empty() {
            return false;
        }
        self.emit_update(
            id,
            RingFlowUpdate {
                method: Some(trimmed),
                ..Default::default()
            },
        );
        true
    }

    fn retarget(&self, id: u64, host: &str, path: &str, url: &str) {
        self.emit_update(
            id,
            RingFlowUpdate {
                target: Some((host.to_string(), path.to_string(), url.to_string())),
                ..Default::default()
            },
        );
    }

    fn replace_request(&self, id: u64, headers: Vec<(String, String)>, body: Option<Vec<u8>>) {
        let clear_body = body.is_some();
        self.emit_update(
            id,
            RingFlowUpdate {
                request_headers: Some((headers, clear_body)),
                ..Default::default()
            },
        );
        if let Some(bytes) = body
            && !bytes.is_empty()
            && let Err(err) =
                self.ring
                    .append_body_chunk(id, Direction::Request, 0, &bytes, self.body_cap, true)
        {
            log::debug!("ring_log replace_request body({id}) failed: {err:#}");
        }
    }

    fn replace_response(
        &self,
        id: u64,
        status: u16,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
    ) {
        let clear_response_body = body.is_some();
        self.emit_update(
            id,
            RingFlowUpdate {
                response: Some(RingResponseHead {
                    status,
                    response_at: crate::clock::now(),
                    headers,
                    protocol: None,
                }),
                clear_response_body,
                ..Default::default()
            },
        );
        if let Some(bytes) = body
            && !bytes.is_empty()
            && let Err(err) =
                self.ring
                    .append_body_chunk(id, Direction::Response, 0, &bytes, self.body_cap, true)
        {
            log::debug!("ring_log replace_response body({id}) failed: {err:#}");
        }
    }

    fn add_message(&self, id: u64, direction: Direction, kind: &str, text: &str) {
        self.emit_update(
            id,
            RingFlowUpdate {
                message: Some((direction, kind.to_string(), text.to_string())),
                ..Default::default()
            },
        );
    }

    fn set_rule_hits(&self, id: u64, hit: &str, details: &[RuleHit]) {
        self.emit_update(
            id,
            RingFlowUpdate {
                rule_hits_set: Some((hit.to_string(), details.to_vec())),
                ..Default::default()
            },
        );
    }

    fn append_rule_hit(&self, id: u64, hit: &RuleHit) {
        self.emit_update(
            id,
            RingFlowUpdate {
                rule_hit_append: Some(hit.clone()),
                ..Default::default()
            },
        );
    }

    fn set_comment(&self, id: u64, comment: &str) -> bool {
        self.emit_update(
            id,
            RingFlowUpdate {
                comment: Some(comment.trim().to_string()),
                ..Default::default()
            },
        );
        true
    }

    fn append_comment(&self, id: u64, note: &str) -> bool {
        if note.is_empty() {
            return false;
        }
        self.emit_update(
            id,
            RingFlowUpdate {
                comment_append: Some(note.to_string()),
                ..Default::default()
            },
        );
        true
    }

    fn set_pinned(&self, id: u64, pinned: bool) -> bool {
        self.emit_update(
            id,
            RingFlowUpdate {
                pinned: Some(pinned),
                ..Default::default()
            },
        );
        true
    }

    fn has_request_bytes(&self, id: u64) -> bool {
        self.ring.has_request_bytes(id)
    }

    fn request_body_snapshot(&self, _id: u64) -> Option<Vec<u8>> {
        None
    }

    fn clear(&self) {
        if let Err(err) = self.ring.clear() {
            log::debug!("ring_log clear failed: {err:#}");
        }
    }
}
