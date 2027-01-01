//! Live WebSocket bidirectional relay with frame-boundary injection and `ws-replace` rewriting.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use anyhow::{Result, anyhow};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::rules::{self, Rule};
use crate::session::Direction;
use crate::ws::{self, OP_BINARY, OP_CONT, OP_TEXT, WireFrame, WsWireFeed};

use super::Hub;

const WS_INJECT_QUEUE_CAP: usize = 128;

#[derive(Debug)]
pub(super) struct WsInjectMsg {
    pub(super) opcode: u8,
    pub(super) payload: Vec<u8>,
}

#[derive(Clone)]
pub(super) struct WsChannelEntry {
    pub(super) to_origin: mpsc::Sender<WsInjectMsg>,
    pub(super) to_client: mpsc::Sender<WsInjectMsg>,
}

struct WsChannelGuard<'a> {
    hub: &'a Hub,
    id: u64,
}

impl Drop for WsChannelGuard<'_> {
    fn drop(&mut self) {
        let removed = self
            .hub
            .ws_channels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&self.id)
            .is_some();
        if removed {
            self.hub.touch();
        }
    }
}

struct WsTextAccum {
    rsv: u8,
    masked: bool,
    payload: Vec<u8>,
    raw_chunks: Vec<Vec<u8>>,
}

struct RelaySide<'a> {
    direction: Direction,
    mask_injected: bool,
    feed: WsWireFeed,
    deferred: VecDeque<WsInjectMsg>,
    text_accum: Option<WsTextAccum>,
    active_frag: Option<u8>,
    hub: &'a Hub,
    flow_id: u64,
    host: &'a str,
    path: &'a str,
}

impl<'a> RelaySide<'a> {
    fn new(hub: &'a Hub, flow_id: u64, direction: Direction, host: &'a str, path: &'a str) -> Self {
        Self {
            direction,
            mask_injected: direction == Direction::Request,
            feed: WsWireFeed::default(),
            deferred: VecDeque::new(),
            text_accum: None,
            active_frag: None,
            hub,
            flow_id,
            host,
            path,
        }
    }

    fn in_fragment(&self) -> bool {
        self.text_accum.is_some() || self.active_frag.is_some()
    }

    fn can_emit_msg(&self, opcode: u8, allow_with_partial: bool) -> bool {
        if self.feed.is_gave_up() {
            return false;
        }
        if !allow_with_partial && self.feed.has_partial_frame() {
            return false;
        }
        let is_ctrl = (opcode & 0x08) != 0;
        is_ctrl || !self.in_fragment()
    }

    async fn emit_injected<W: AsyncWrite + Unpin>(
        &self,
        msg: WsInjectMsg,
        writer: &mut W,
    ) -> Result<()> {
        let encoded = ws::encode_frame(msg.opcode, &msg.payload, self.mask_injected)
            .map_err(|e| anyhow!(e))?;
        self.hub.add_message(
            self.flow_id,
            self.direction,
            ws::frame_label(msg.opcode),
            ws::frame_text(msg.opcode, &msg.payload),
        );
        writer.write_all(&encoded).await?;
        Ok(())
    }

    async fn drain_deferred<W: AsyncWrite + Unpin>(
        &mut self,
        writer: &mut W,
        allow_with_partial: bool,
    ) -> Result<()> {
        while let Some(front) = self.deferred.front() {
            if !self.can_emit_msg(front.opcode, allow_with_partial) {
                break;
            }
            let msg = self.deferred.pop_front().expect("checked front");
            self.emit_injected(msg, writer).await?;
        }
        Ok(())
    }

    async fn handle_injected<W: AsyncWrite + Unpin>(
        &mut self,
        msg: WsInjectMsg,
        writer: &mut W,
    ) -> Result<()> {
        if self.deferred.is_empty() && self.can_emit_msg(msg.opcode, false) {
            return self.emit_injected(msg, writer).await;
        }
        if !self.feed.is_gave_up() && self.deferred.len() < WS_INJECT_QUEUE_CAP {
            self.deferred.push_back(msg);
        }
        Ok(())
    }

    async fn write_text_frame<W: AsyncWrite + Unpin>(
        &self,
        rsv: u8,
        masked: bool,
        payload: &[u8],
        raw_fallback: Option<&[u8]>,
        writer: &mut W,
    ) -> Result<()> {
        if let Some(rewritten) =
            self.hub
                .apply_ws_replace(self.flow_id, self.host, self.path, self.direction, payload)
        {
            self.hub.add_message(
                self.flow_id,
                self.direction,
                ws::frame_label(OP_TEXT),
                ws::frame_text(OP_TEXT, &rewritten),
            );
            let encoded = ws::encode_frame_with_flags(
                true,
                rsv,
                OP_TEXT,
                &rewritten,
                masked.then(ws::next_mask_key),
            )
            .map_err(|e| anyhow!(e))?;
            writer.write_all(&encoded).await?;
        } else {
            self.hub.add_message(
                self.flow_id,
                self.direction,
                ws::frame_label(OP_TEXT),
                ws::frame_text(OP_TEXT, payload),
            );
            if let Some(raw) = raw_fallback {
                writer.write_all(raw).await?;
            } else {
                let encoded = ws::encode_frame_with_flags(
                    true,
                    rsv,
                    OP_TEXT,
                    payload,
                    masked.then(ws::next_mask_key),
                )
                .map_err(|e| anyhow!(e))?;
                writer.write_all(&encoded).await?;
            }
        }
        Ok(())
    }

    async fn write_accum_untouched<W: AsyncWrite + Unpin>(
        &self,
        acc: &WsTextAccum,
        writer: &mut W,
    ) -> Result<()> {
        self.hub.add_message(
            self.flow_id,
            self.direction,
            ws::frame_label(OP_TEXT),
            ws::frame_text(OP_TEXT, &acc.payload),
        );
        for chunk in &acc.raw_chunks {
            writer.write_all(chunk).await?;
        }
        Ok(())
    }

    async fn handle_continuation_frame<W: AsyncWrite + Unpin>(
        &mut self,
        frame: WireFrame,
        writer: &mut W,
    ) -> Result<()> {
        let Some(mut acc) = self.text_accum.take() else {
            let orig = self.active_frag.unwrap_or(OP_CONT);
            if frame.fin {
                self.active_frag = None;
            }
            self.hub.add_message(
                self.flow_id,
                self.direction,
                ws::frame_label(orig),
                ws::frame_text(orig, &frame.payload),
            );
            writer.write_all(&frame.raw).await?;
            return Ok(());
        };
        if acc.payload.len().saturating_add(frame.payload.len()) > ws::MAX_FRAME_PAYLOAD as usize {
            self.write_accum_untouched(&acc, writer).await?;
            self.hub.add_message(
                self.flow_id,
                self.direction,
                ws::frame_label(OP_TEXT),
                ws::frame_text(OP_TEXT, &frame.payload),
            );
            writer.write_all(&frame.raw).await?;
            if !frame.fin {
                self.active_frag = Some(OP_TEXT);
            }
            return Ok(());
        }
        acc.payload.extend_from_slice(&frame.payload);
        acc.raw_chunks.push(frame.raw);
        if frame.fin {
            if let Some(rewritten) = self.hub.apply_ws_replace(
                self.flow_id,
                self.host,
                self.path,
                self.direction,
                &acc.payload,
            ) {
                self.hub.add_message(
                    self.flow_id,
                    self.direction,
                    ws::frame_label(OP_TEXT),
                    ws::frame_text(OP_TEXT, &rewritten),
                );
                let encoded = ws::encode_frame_with_flags(
                    true,
                    acc.rsv,
                    OP_TEXT,
                    &rewritten,
                    acc.masked.then(ws::next_mask_key),
                )
                .map_err(|e| anyhow!(e))?;
                writer.write_all(&encoded).await?;
            } else {
                self.write_accum_untouched(&acc, writer).await?;
            }
        } else {
            self.text_accum = Some(acc);
        }
        Ok(())
    }

    async fn handle_frame<W: AsyncWrite + Unpin>(
        &mut self,
        frame: WireFrame,
        writer: &mut W,
    ) -> Result<()> {
        match frame.opcode {
            OP_TEXT if frame.fin && self.text_accum.is_none() => {
                self.write_text_frame(
                    frame.rsv,
                    frame.masked,
                    &frame.payload,
                    Some(&frame.raw),
                    writer,
                )
                .await
            }
            OP_TEXT => {
                if self
                    .hub
                    .has_ws_replace_for(self.host, self.path, self.direction)
                {
                    self.text_accum = Some(WsTextAccum {
                        rsv: frame.rsv,
                        masked: frame.masked,
                        payload: frame.payload,
                        raw_chunks: vec![frame.raw],
                    });
                } else {
                    self.active_frag = Some(OP_TEXT);
                    self.hub.add_message(
                        self.flow_id,
                        self.direction,
                        ws::frame_label(OP_TEXT),
                        ws::frame_text(OP_TEXT, &frame.payload),
                    );
                    writer.write_all(&frame.raw).await?;
                }
                Ok(())
            }
            OP_BINARY => {
                if !frame.fin {
                    self.active_frag = Some(OP_BINARY);
                }
                self.hub.add_message(
                    self.flow_id,
                    self.direction,
                    ws::frame_label(OP_BINARY),
                    ws::frame_text(OP_BINARY, &frame.payload),
                );
                writer.write_all(&frame.raw).await?;
                Ok(())
            }
            OP_CONT => self.handle_continuation_frame(frame, writer).await,
            opcode => {
                self.hub.add_message(
                    self.flow_id,
                    self.direction,
                    ws::frame_label(opcode),
                    ws::frame_text(opcode, &frame.payload),
                );
                writer.write_all(&frame.raw).await?;
                Ok(())
            }
        }
    }

    async fn process_chunk<W: AsyncWrite + Unpin>(
        &mut self,
        data: &[u8],
        writer: &mut W,
    ) -> Result<()> {
        let step = self.feed.push(data);
        for frame in step.frames {
            self.handle_frame(frame, writer).await?;
            // Frame boundary reached; drain eligible queued injections before any partial next frame.
            self.drain_deferred(writer, true).await?;
        }
        if let Some(tail) = step.raw_tail {
            if let Some(acc) = self.text_accum.take() {
                for chunk in acc.raw_chunks {
                    writer.write_all(&chunk).await?;
                }
            }
            self.deferred.clear();
            writer.write_all(&tail).await?;
        }
        Ok(())
    }

    async fn flush_uncommitted<W: AsyncWrite + Unpin>(&mut self, writer: &mut W) -> Result<()> {
        if let Some(acc) = self.text_accum.take() {
            for chunk in acc.raw_chunks {
                writer.write_all(&chunk).await?;
            }
        }
        let pending = self.feed.take_pending();
        if !pending.is_empty() {
            writer.write_all(&pending).await?;
        }
        self.deferred.clear();
        Ok(())
    }
}

impl Hub {
    fn register_ws_channel(
        &self,
        id: u64,
    ) -> (
        mpsc::Receiver<WsInjectMsg>,
        mpsc::Receiver<WsInjectMsg>,
        WsChannelGuard<'_>,
    ) {
        let (to_origin_tx, to_origin_rx) = mpsc::channel(WS_INJECT_QUEUE_CAP);
        let (to_client_tx, to_client_rx) = mpsc::channel(WS_INJECT_QUEUE_CAP);
        {
            let mut guard = self
                .ws_channels
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.insert(
                id,
                WsChannelEntry {
                    to_origin: to_origin_tx,
                    to_client: to_client_tx,
                },
            );
        }
        self.touch();
        (to_origin_rx, to_client_rx, WsChannelGuard { hub: self, id })
    }

    /// Returns flow IDs with active live WebSocket connections, sorted ascending.
    pub fn active_ws_ids(&self) -> Vec<u64> {
        let guard = self
            .ws_channels
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let mut ids: Vec<u64> = guard.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Returns true if `flow_id` currently has an active live WebSocket tunnel.
    pub fn is_ws_active(&self, flow_id: u64) -> bool {
        self.ws_channels
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .contains_key(&flow_id)
    }

    /// Injects one RFC 6455 frame into a live WebSocket connection on `flow_id`.
    /// `Direction::Request` sends masked frames client -> origin; `Direction::Response`
    /// sends unmasked frames origin -> client.
    pub fn inject_ws_frame(
        &self,
        flow_id: u64,
        direction: Direction,
        opcode: u8,
        payload: Vec<u8>,
    ) -> Result<()> {
        ws::validate_frame_input(opcode, &payload).map_err(|e| anyhow!(e))?;
        let tx = {
            let guard = self
                .ws_channels
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            let entry = guard
                .get(&flow_id)
                .ok_or_else(|| anyhow!("WebSocket 未连接或已关闭"))?;
            match direction {
                Direction::Request => entry.to_origin.clone(),
                Direction::Response => entry.to_client.clone(),
            }
        };
        tx.try_send(WsInjectMsg { opcode, payload })
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => anyhow!("WebSocket 发送队列已满"),
                mpsc::error::TrySendError::Closed(_) => anyhow!("WebSocket 连接已关闭"),
            })
    }

    pub(super) fn has_ws_replace_for(&self, host: &str, path: &str, direction: Direction) -> bool {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return false;
        }
        let snap = self.cfg_snap.load();
        if !snap.has_ws_replace_rules {
            return false;
        }
        snap.rules.iter().any(|rule| {
            matches!(rule, Rule::WsReplace { direction: d, .. } if d.matches(direction))
                && rule.matches_location(host, path)
        })
    }

    pub(super) fn apply_ws_replace(
        &self,
        id: u64,
        host: &str,
        path: &str,
        direction: Direction,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        if !self.apply_rules.load(Ordering::Relaxed) {
            return None;
        }
        let snap = self.cfg_snap.load();
        if !snap.has_ws_replace_rules {
            return None;
        }
        let text = std::str::from_utf8(payload).ok()?;
        let (rewritten, hits) =
            rules::apply_ws_replace(&snap.attributed_rules, host, path, direction, text)?;
        for hit in hits {
            self.append_rule_hit(id, hit);
        }
        Some(rewritten.into_bytes())
    }
}

/// Forwards WebSocket frames at frame boundaries, applies `ws-replace` to matching UTF-8
/// text frames, and interleaves injected frames without splitting existing frames/fragments.
pub(super) async fn copy_with_messages<A, B>(
    client: &mut A,
    origin: &mut B,
    hub: &Hub,
    id: u64,
    initial_to_client: &[u8],
) -> Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let (host, path) = hub
        .with_session(|session| {
            session
                .get(id)
                .map(|flow| (flow.host.clone(), flow.path.clone()))
        })
        .unwrap_or_default();
    let (mut rx_to_origin, mut rx_to_client, _ws_guard) = hub.register_ws_channel(id);
    let mut to_origin = RelaySide::new(hub, id, Direction::Request, &host, &path);
    let mut to_client = RelaySide::new(hub, id, Direction::Response, &host, &path);

    if !initial_to_client.is_empty() {
        to_client.process_chunk(initial_to_client, client).await?;
    }

    let mut client_buf = vec![0u8; 16 * 1024];
    let mut origin_buf = vec![0u8; 16 * 1024];
    let mut client_done = false;
    let mut origin_done = false;
    while !(client_done && origin_done) {
        tokio::select! {
            result = client.read(&mut client_buf), if !client_done => {
                let n = result?;
                if n == 0 {
                    client_done = true;
                    to_origin.flush_uncommitted(origin).await?;
                    origin.shutdown().await.ok();
                } else {
                    to_origin.process_chunk(&client_buf[..n], origin).await?;
                }
            }
            result = origin.read(&mut origin_buf), if !origin_done => {
                let n = result?;
                if n == 0 {
                    origin_done = true;
                    to_client.flush_uncommitted(client).await?;
                    client.shutdown().await.ok();
                } else {
                    to_client.process_chunk(&origin_buf[..n], client).await?;
                }
            }
            Some(msg) = rx_to_origin.recv(), if !client_done => {
                to_origin.handle_injected(msg, origin).await?;
            }
            Some(msg) = rx_to_client.recv(), if !origin_done => {
                to_client.handle_injected(msg, client).await?;
            }
        }
    }
    Ok(())
}
