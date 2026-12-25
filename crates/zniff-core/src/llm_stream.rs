use std::borrow::Cow;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::time::Duration;

use serde::Deserialize;

use crate::present::{self, SseEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmProvider {
    OpenAiChat,
    OpenAiResponses,
    Anthropic,
    Gemini,
}

impl LlmProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAiChat => "OpenAI Chat",
            Self::OpenAiResponses => "OpenAI Responses",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Gemini",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LlmUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmStreamSummary {
    pub provider: LlmProvider,
    pub model: Option<String>,
    pub finish_reason: Option<String>,
    pub thinking: String,
    pub content: String,
    pub tool_calls: Vec<LlmToolCall>,
    pub usage: LlmUsage,
    pub chunk_count: usize,
    pub ttft_ms: Option<u64>,
    pub total_ms: Option<u64>,
}

impl LlmStreamSummary {
    pub fn tokens_per_sec(&self) -> Option<f64> {
        let out = self.usage.output_tokens?;
        let total = self.total_ms?;
        if out == 0 || total == 0 {
            return None;
        }
        let gen_ms = match self.ttft_ms {
            Some(ttft) if total > ttft => total - ttft,
            _ => total,
        };
        if gen_ms == 0 {
            return None;
        }
        Some(out as f64 / (gen_ms as f64 / 1000.0))
    }
}

#[derive(Default)]
struct Accumulator {
    provider: Option<LlmProvider>,
    model: Option<String>,
    finish_reason: Option<String>,
    thinking: String,
    content: String,
    tools: BTreeMap<usize, LlmToolCall>,
    tool_id_to_slot: BTreeMap<String, usize>,
    next_tool_slot: usize,
    usage: LlmUsage,
    chunk_count: usize,
}

impl Accumulator {
    fn tool_slot(&mut self, index: usize) -> &mut LlmToolCall {
        if index >= self.next_tool_slot {
            self.next_tool_slot = index + 1;
        }
        self.tools.entry(index).or_insert_with(|| LlmToolCall {
            id: String::new(),
            name: String::new(),
            arguments: String::new(),
        })
    }

    fn slot_for_item_id(&mut self, item_id: &str) -> usize {
        if let Some(&slot) = self.tool_id_to_slot.get(item_id) {
            return slot;
        }
        let slot = self.next_tool_slot;
        self.next_tool_slot += 1;
        if !item_id.is_empty() {
            self.tool_id_to_slot.insert(item_id.to_string(), slot);
        }
        self.tools.entry(slot).or_insert_with(|| LlmToolCall {
            id: item_id.to_string(),
            name: String::new(),
            arguments: String::new(),
        });
        slot
    }

    fn record_openai_usage(&mut self, usage: &RawOpenAiUsage) {
        if let Some(v) = usage.prompt_tokens.or(usage.input_tokens) {
            self.usage.input_tokens = Some(v);
        }
        if let Some(v) = usage.completion_tokens.or(usage.output_tokens) {
            self.usage.output_tokens = Some(v);
        }
        if let Some(v) = usage
            .completion_tokens_details
            .as_ref()
            .or(usage.output_tokens_details.as_ref())
            .and_then(|d| d.reasoning_tokens)
        {
            self.usage.reasoning_tokens = Some(v);
        }
        if let Some(v) = usage.total_tokens {
            self.usage.total_tokens = Some(v);
        }
    }

    fn finish(self, ttfb: Option<Duration>, total: Option<Duration>) -> Option<LlmStreamSummary> {
        let provider = self.provider?;
        if self.chunk_count == 0 {
            return None;
        }
        Some(LlmStreamSummary {
            provider,
            model: self.model,
            finish_reason: self.finish_reason,
            thinking: self.thinking,
            content: self.content,
            tool_calls: self.tools.into_values().collect(),
            usage: self.usage,
            chunk_count: self.chunk_count,
            ttft_ms: ttfb.map(|d| d.as_millis() as u64),
            total_ms: total.map(|d| d.as_millis() as u64),
        })
    }
}

struct SseFrame<'a> {
    event: &'a str,
    data: Cow<'a, str>,
}

struct SseFrameIter<'a> {
    lines: std::str::Split<'a, char>,
    event: &'a str,
}

impl<'a> SseFrameIter<'a> {
    fn new(body: &'a str) -> Self {
        Self {
            lines: body.split('\n'),
            event: "message",
        }
    }
}

impl<'a> Iterator for SseFrameIter<'a> {
    type Item = SseFrame<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut first: Option<&'a str> = None;
        let mut multi: Option<String> = None;

        for raw_line in self.lines.by_ref() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                if let Some(buf) = multi.take() {
                    let event = std::mem::replace(&mut self.event, "message");
                    return Some(SseFrame {
                        event,
                        data: Cow::Owned(buf),
                    });
                }
                if let Some(single) = first.take() {
                    let event = std::mem::replace(&mut self.event, "message");
                    return Some(SseFrame {
                        event,
                        data: Cow::Borrowed(single),
                    });
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = value,
                "data" => {
                    if let Some(buf) = multi.as_mut() {
                        buf.push('\n');
                        buf.push_str(value);
                    } else if let Some(prev) = first.take() {
                        let mut buf = String::with_capacity(prev.len() + 1 + value.len());
                        buf.push_str(prev);
                        buf.push('\n');
                        buf.push_str(value);
                        multi = Some(buf);
                    } else {
                        first = Some(value);
                    }
                }
                _ => {}
            }
        }

        if let Some(buf) = multi {
            let event = std::mem::replace(&mut self.event, "message");
            Some(SseFrame {
                event,
                data: Cow::Owned(buf),
            })
        } else {
            first.map(|single| {
                let event = std::mem::replace(&mut self.event, "message");
                SseFrame {
                    event,
                    data: Cow::Borrowed(single),
                }
            })
        }
    }
}

fn contains_ascii_ignore_case(haystack: &str, needle: &[u8]) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Parses an HTTP response body into an aggregated [`LlmStreamSummary`] when it is a
/// recognized LLM `text/event-stream`.
pub fn parse_llm_sse_body(
    response_headers: &[(String, String)],
    response_body: &[u8],
    ttfb: Option<Duration>,
    total: Option<Duration>,
) -> Option<LlmStreamSummary> {
    let kind = present::content_type(response_headers)?;
    if !contains_ascii_ignore_case(kind, b"event-stream") {
        return None;
    }
    let text = std::str::from_utf8(response_body).ok()?;
    let mut acc = Accumulator::default();
    for frame in SseFrameIter::new(text) {
        consume_raw_event(&mut acc, frame.event, &frame.data);
    }
    acc.finish(ttfb, total)
}

/// Aggregates parsed SSE events from OpenAI Chat, OpenAI Responses, Anthropic, or Gemini.
pub fn parse_llm_sse_events(
    events: &[SseEvent],
    ttfb: Option<Duration>,
    total: Option<Duration>,
) -> Option<LlmStreamSummary> {
    let mut acc = Accumulator::default();
    for ev in events {
        consume_raw_event(&mut acc, &ev.event, &ev.data);
    }
    acc.finish(ttfb, total)
}

fn consume_raw_event(acc: &mut Accumulator, event_name: &str, raw_data: &str) {
    let data = raw_data.trim();
    if data.is_empty() || data == "[DONE]" {
        return;
    }
    let Ok(chunk) = serde_json::from_str::<RawSseChunk<'_>>(data) else {
        return;
    };
    if consume_event(acc, event_name, &chunk) {
        acc.chunk_count += 1;
    }
}

struct FirstItem<T>(Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for FirstItem<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SeqVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for SeqVisitor<T> {
            type Value = FirstItem<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a sequence")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let first = seq.next_element::<T>()?;
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(FirstItem(first))
            }
        }
        deserializer.deserialize_seq(SeqVisitor(PhantomData))
    }
}

enum RawTopDelta<'a> {
    Text(Cow<'a, str>),
    Anthropic(RawAnthropicDelta<'a>),
    Ignored,
}

impl<'de: 'a, 'a> Deserialize<'de> for RawTopDelta<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DeltaVisitor<'a>(PhantomData<&'a ()>);
        impl<'de: 'a, 'a> serde::de::Visitor<'de> for DeltaVisitor<'a> {
            type Value = RawTopDelta<'a>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a delta string or object")
            }

            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                v: &'de str,
            ) -> Result<Self::Value, E> {
                Ok(RawTopDelta::Text(Cow::Borrowed(v)))
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(RawTopDelta::Text(Cow::Owned(v.to_owned())))
            }

            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(RawTopDelta::Text(Cow::Owned(v)))
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(RawTopDelta::Ignored)
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                RawAnthropicDelta::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    .map(RawTopDelta::Anthropic)
            }
        }
        deserializer.deserialize_any(DeltaVisitor(PhantomData))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSseChunk<'a> {
    #[serde(borrow)]
    object: Option<Cow<'a, str>>,
    #[serde(borrow, rename = "type")]
    ev_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    status: Option<Cow<'a, str>>,
    usage: Option<RawOpenAiUsage>,
    #[serde(borrow)]
    choices: Option<FirstItem<RawChoice<'a>>>,
    #[serde(borrow)]
    delta: Option<RawTopDelta<'a>>,
    #[serde(borrow)]
    item: Option<RawResponseItem<'a>>,
    #[serde(borrow)]
    item_id: Option<Cow<'a, str>>,
    output_index: Option<u64>,
    #[serde(borrow)]
    response: Option<RawResponseMeta<'a>>,
    index: Option<u64>,
    #[serde(borrow)]
    message: Option<RawAnthropicMessage<'a>>,
    #[serde(borrow)]
    content_block: Option<RawContentBlock<'a>>,
    #[serde(borrow, rename = "modelVersion")]
    model_version: Option<Cow<'a, str>>,
    #[serde(rename = "usageMetadata")]
    usage_metadata: Option<RawGeminiUsage>,
    #[serde(borrow)]
    candidates: Option<FirstItem<RawGeminiCandidate<'a>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawOpenAiUsage {
    prompt_tokens: Option<u64>,
    input_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    output_tokens: Option<u64>,
    completion_tokens_details: Option<RawReasoningDetails>,
    output_tokens_details: Option<RawReasoningDetails>,
    total_tokens: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawReasoningDetails {
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChoice<'a> {
    #[serde(borrow)]
    delta: Option<RawChatDelta<'a>>,
    #[serde(borrow)]
    finish_reason: Option<Cow<'a, str>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChatDelta<'a> {
    #[serde(borrow)]
    content: Option<Cow<'a, str>>,
    #[serde(borrow)]
    reasoning_content: Option<Cow<'a, str>>,
    #[serde(borrow)]
    reasoning: Option<Cow<'a, str>>,
    #[serde(borrow)]
    tool_calls: Option<Vec<RawChatToolCall<'a>>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChatToolCall<'a> {
    index: Option<u64>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    function: Option<RawChatFunction<'a>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChatFunction<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow)]
    arguments: Option<Cow<'a, str>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawResponseItem<'a> {
    #[serde(borrow, rename = "type")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    call_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawResponseMeta<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    #[serde(borrow)]
    status: Option<Cow<'a, str>>,
    usage: Option<RawOpenAiUsage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAnthropicMessage<'a> {
    #[serde(borrow)]
    model: Option<Cow<'a, str>>,
    usage: Option<RawOpenAiUsage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawContentBlock<'a> {
    #[serde(borrow, rename = "type")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAnthropicDelta<'a> {
    #[serde(borrow, rename = "type")]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
    #[serde(borrow)]
    thinking: Option<Cow<'a, str>>,
    #[serde(borrow)]
    partial_json: Option<Cow<'a, str>>,
    #[serde(borrow)]
    stop_reason: Option<Cow<'a, str>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawGeminiUsage {
    prompt_token_count: Option<u64>,
    candidates_token_count: Option<u64>,
    thoughts_token_count: Option<u64>,
    total_token_count: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawGeminiCandidate<'a> {
    #[serde(borrow)]
    finish_reason: Option<Cow<'a, str>>,
    #[serde(borrow)]
    content: Option<RawGeminiContent<'a>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawGeminiContent<'a> {
    #[serde(borrow)]
    parts: Option<Vec<RawGeminiPart<'a>>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct RawGeminiPart<'a> {
    thought: Option<bool>,
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
    #[serde(borrow)]
    function_call: Option<RawGeminiFunctionCall<'a>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawGeminiFunctionCall<'a> {
    #[serde(borrow)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
    args: Option<serde_json::Value>,
}

fn consume_event(acc: &mut Accumulator, event_name: &str, chunk: &RawSseChunk<'_>) -> bool {
    if is_openai_chat(chunk) {
        consume_openai_chat(acc, chunk);
        return true;
    }
    let ev_type = chunk.ev_type.as_deref().unwrap_or(event_name);
    if ev_type.starts_with("response.") {
        consume_openai_responses(acc, ev_type, chunk);
        return true;
    }
    if is_anthropic_event(ev_type) {
        consume_anthropic(acc, ev_type, chunk);
        return true;
    }
    if is_gemini_chunk(chunk) {
        consume_gemini(acc, chunk);
        return true;
    }
    false
}

fn is_openai_chat(chunk: &RawSseChunk<'_>) -> bool {
    chunk.object.as_deref() == Some("chat.completion.chunk")
        || chunk
            .choices
            .as_ref()
            .and_then(|first| first.0.as_ref())
            .and_then(|choice| choice.delta.as_ref())
            .is_some()
}

fn consume_openai_chat(acc: &mut Accumulator, chunk: &RawSseChunk<'_>) {
    acc.provider.get_or_insert(LlmProvider::OpenAiChat);
    if let Some(model) = chunk.model.as_deref()
        && !model.is_empty()
    {
        acc.model = Some(model.to_string());
    }
    if let Some(usage) = chunk.usage.as_ref() {
        acc.record_openai_usage(usage);
    }
    let Some(choice) = chunk.choices.as_ref().and_then(|first| first.0.as_ref()) else {
        return;
    };
    if let Some(reason) = choice.finish_reason.as_deref()
        && !reason.is_empty()
    {
        acc.finish_reason = Some(reason.to_string());
    }
    let Some(delta) = choice.delta.as_ref() else {
        return;
    };
    if let Some(text) = delta.content.as_deref() {
        acc.content.push_str(text);
    }
    if let Some(reason_text) = delta
        .reasoning_content
        .as_deref()
        .or(delta.reasoning.as_deref())
    {
        acc.thinking.push_str(reason_text);
    }
    if let Some(tcs) = delta.tool_calls.as_deref() {
        for tc in tcs {
            let idx = tc.index.unwrap_or(0) as usize;
            let slot = acc.tool_slot(idx);
            if let Some(id) = tc.id.as_deref()
                && !id.is_empty()
            {
                slot.id = id.to_string();
            }
            if let Some(func) = tc.function.as_ref() {
                if let Some(name) = func.name.as_deref()
                    && !name.is_empty()
                {
                    slot.name = name.to_string();
                }
                if let Some(args) = func.arguments.as_deref() {
                    slot.arguments.push_str(args);
                }
            }
        }
    }
}

fn consume_openai_responses(acc: &mut Accumulator, ev_type: &str, chunk: &RawSseChunk<'_>) {
    acc.provider.get_or_insert(LlmProvider::OpenAiResponses);
    match ev_type {
        "response.output_text.delta" => {
            if let Some(RawTopDelta::Text(delta)) = chunk.delta.as_ref() {
                acc.content.push_str(delta);
            }
        }
        "response.reasoning_summary_text.delta"
        | "response.reasoning_text.delta"
        | "response.reasoning.delta" => {
            if let Some(RawTopDelta::Text(delta)) = chunk.delta.as_ref() {
                acc.thinking.push_str(delta);
            }
        }
        "response.output_item.added" => {
            let Some(item) = chunk.item.as_ref() else {
                return;
            };
            if item.kind.as_deref() != Some("function_call") {
                return;
            }
            let item_id = item.id.as_deref().unwrap_or("");
            let slot_idx = if !item_id.is_empty() {
                acc.slot_for_item_id(item_id)
            } else {
                chunk.output_index.unwrap_or(0) as usize
            };
            let call_id = item.call_id.as_deref().or(item.id.as_deref()).unwrap_or("");
            let name = item.name.as_deref().unwrap_or("");
            let slot = acc.tool_slot(slot_idx);
            if !call_id.is_empty() {
                slot.id = call_id.to_string();
            }
            if !name.is_empty() {
                slot.name = name.to_string();
            }
        }
        "response.function_call_arguments.delta" => {
            let item_id = chunk.item_id.as_deref().unwrap_or("");
            let slot_idx = if !item_id.is_empty() {
                acc.slot_for_item_id(item_id)
            } else {
                chunk.output_index.unwrap_or(0) as usize
            };
            if let Some(RawTopDelta::Text(delta)) = chunk.delta.as_ref() {
                acc.tool_slot(slot_idx).arguments.push_str(delta);
            }
        }
        "response.created" | "response.in_progress" | "response.completed" => {
            let model = chunk
                .response
                .as_ref()
                .and_then(|r| r.model.as_deref())
                .or(chunk.model.as_deref());
            if let Some(model) = model
                && !model.is_empty()
            {
                acc.model = Some(model.to_string());
            }
            if ev_type == "response.completed" {
                let status = chunk
                    .response
                    .as_ref()
                    .and_then(|r| r.status.as_deref())
                    .or(chunk.status.as_deref());
                if let Some(status) = status
                    && !status.is_empty()
                {
                    acc.finish_reason = Some(status.to_string());
                }
                let usage = chunk
                    .response
                    .as_ref()
                    .and_then(|r| r.usage.as_ref())
                    .or(chunk.usage.as_ref());
                if let Some(usage) = usage {
                    acc.record_openai_usage(usage);
                }
            }
        }
        _ => {}
    }
}

fn is_anthropic_event(ev_type: &str) -> bool {
    matches!(
        ev_type,
        "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop"
    )
}

fn consume_anthropic(acc: &mut Accumulator, ev_type: &str, chunk: &RawSseChunk<'_>) {
    acc.provider.get_or_insert(LlmProvider::Anthropic);
    match ev_type {
        "message_start" => {
            let model = chunk
                .message
                .as_ref()
                .and_then(|m| m.model.as_deref())
                .or(chunk.model.as_deref());
            if let Some(model) = model
                && !model.is_empty()
            {
                acc.model = Some(model.to_string());
            }
            let inp = chunk
                .message
                .as_ref()
                .and_then(|m| m.usage.as_ref())
                .or(chunk.usage.as_ref())
                .and_then(|u| u.input_tokens);
            if let Some(inp) = inp {
                acc.usage.input_tokens = Some(inp);
            }
        }
        "content_block_start" => {
            let idx = chunk.index.unwrap_or(0) as usize;
            let Some(block) = chunk.content_block.as_ref() else {
                return;
            };
            if block.kind.as_deref() == Some("tool_use") {
                let slot = acc.tool_slot(idx);
                if let Some(id) = block.id.as_deref() {
                    slot.id = id.to_string();
                }
                if let Some(name) = block.name.as_deref() {
                    slot.name = name.to_string();
                }
            }
        }
        "content_block_delta" => {
            let idx = chunk.index.unwrap_or(0) as usize;
            let Some(RawTopDelta::Anthropic(delta)) = chunk.delta.as_ref() else {
                return;
            };
            match delta.kind.as_deref().unwrap_or("") {
                "text_delta" => {
                    if let Some(text) = delta.text.as_deref() {
                        acc.content.push_str(text);
                    }
                }
                "thinking_delta" => {
                    if let Some(text) = delta.thinking.as_deref() {
                        acc.thinking.push_str(text);
                    }
                }
                "input_json_delta" => {
                    if let Some(part) = delta.partial_json.as_deref() {
                        acc.tool_slot(idx).arguments.push_str(part);
                    }
                }
                _ => {}
            }
        }
        "message_delta" => {
            if let Some(RawTopDelta::Anthropic(delta)) = chunk.delta.as_ref()
                && let Some(reason) = delta.stop_reason.as_deref()
                && !reason.is_empty()
            {
                acc.finish_reason = Some(reason.to_string());
            }
            if let Some(out) = chunk.usage.as_ref().and_then(|u| u.output_tokens) {
                acc.usage.output_tokens = Some(out);
            }
        }
        _ => {}
    }
}

fn is_gemini_chunk(chunk: &RawSseChunk<'_>) -> bool {
    chunk
        .candidates
        .as_ref()
        .and_then(|first| first.0.as_ref())
        .and_then(|cand| cand.content.as_ref())
        .and_then(|content| content.parts.as_ref())
        .is_some()
}

fn consume_gemini(acc: &mut Accumulator, chunk: &RawSseChunk<'_>) {
    acc.provider.get_or_insert(LlmProvider::Gemini);
    if let Some(model) = chunk.model_version.as_deref()
        && !model.is_empty()
    {
        acc.model = Some(model.to_string());
    }
    if let Some(usage) = chunk.usage_metadata.as_ref() {
        if let Some(v) = usage.prompt_token_count {
            acc.usage.input_tokens = Some(v);
        }
        if let Some(v) = usage.candidates_token_count {
            acc.usage.output_tokens = Some(v);
        }
        if let Some(v) = usage.thoughts_token_count {
            acc.usage.reasoning_tokens = Some(v);
        }
        if let Some(v) = usage.total_token_count {
            acc.usage.total_tokens = Some(v);
        }
    }
    let Some(cand) = chunk.candidates.as_ref().and_then(|first| first.0.as_ref()) else {
        return;
    };
    if let Some(reason) = cand.finish_reason.as_deref()
        && !reason.is_empty()
    {
        acc.finish_reason = Some(reason.to_string());
    }
    let Some(parts) = cand.content.as_ref().and_then(|ct| ct.parts.as_deref()) else {
        return;
    };
    for part in parts {
        if part.thought == Some(true) {
            if let Some(t) = part.text.as_deref() {
                acc.thinking.push_str(t);
            }
        } else if let Some(t) = part.text.as_deref() {
            acc.content.push_str(t);
        }
        if let Some(fc) = part.function_call.as_ref() {
            let slot_idx = acc.next_tool_slot;
            let name = fc.name.as_deref().unwrap_or("").to_string();
            let id = fc
                .id
                .as_deref()
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{}", slot_idx + 1));
            let arguments = fc
                .args
                .as_ref()
                .and_then(|args| serde_json::to_string(args).ok())
                .unwrap_or_default();
            let slot = acc.tool_slot(slot_idx);
            slot.id = id;
            slot.name = name;
            slot.arguments = arguments;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_chat_stream_with_reasoning_tool_calls_and_usage() {
        let sse = concat!(
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4.1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Check \"}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4.1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"weather\",\"content\":\"Sure\"}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"!\",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\"}}]}}]}\n\n",
            "data: {\"id\":\"1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Tokyo\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":25,\"total_tokens\":37,\"completion_tokens_details\":{\"reasoning_tokens\":10}}}\n\n",
            "data: [DONE]\n\n"
        );
        let headers = vec![("Content-Type".into(), "text/event-stream".into())];
        let summary = parse_llm_sse_body(
            &headers,
            sse.as_bytes(),
            Some(Duration::from_millis(100)),
            Some(Duration::from_millis(600)),
        )
        .unwrap();
        assert_eq!(summary.provider, LlmProvider::OpenAiChat);
        assert_eq!(summary.model.as_deref(), Some("gpt-4.1"));
        assert_eq!(summary.thinking, "Check weather");
        assert_eq!(summary.content, "Sure!");
        assert_eq!(summary.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(summary.tool_calls.len(), 1);
        assert_eq!(summary.tool_calls[0].id, "call_1");
        assert_eq!(summary.tool_calls[0].name, "get_weather");
        assert_eq!(summary.tool_calls[0].arguments, "{\"city\":\"Tokyo\"}");
        assert_eq!(summary.usage.input_tokens, Some(12));
        assert_eq!(summary.usage.output_tokens, Some(25));
        assert_eq!(summary.usage.reasoning_tokens, Some(10));
        assert_eq!(summary.usage.total_tokens, Some(37));
        assert_eq!(summary.tokens_per_sec(), Some(50.0));
    }

    #[test]
    fn parses_openai_responses_anthropic_and_gemini_and_ignores_generic_sse() {
        let responses_sse = concat!(
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"model\":\"o4-mini\"}}\n\n",
            "event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Plan \"}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Done\"}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_r1\",\"name\":\"lookup\"}}\n\n",
            "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"q\\\":\\\"zniff\\\"}\"}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":5,\"output_tokens\":8,\"total_tokens\":13}}}\n\n"
        );
        let r = parse_llm_sse_events(&present::sse_events(responses_sse), None, None).unwrap();
        assert_eq!(r.provider, LlmProvider::OpenAiResponses);
        assert_eq!(r.model.as_deref(), Some("o4-mini"));
        assert_eq!(r.thinking, "Plan ");
        assert_eq!(r.content, "Done");
        assert_eq!(r.tool_calls[0].name, "lookup");
        assert_eq!(r.tool_calls[0].arguments, "{\"q\":\"zniff\"}");
        assert_eq!(r.finish_reason.as_deref(), Some("completed"));

        let claude_sse = concat!(
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":21}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Step 1\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"search\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"k\\\":1}\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":14}}\n\n"
        );
        let a = parse_llm_sse_events(&present::sse_events(claude_sse), None, None).unwrap();
        assert_eq!(a.provider, LlmProvider::Anthropic);
        assert_eq!(a.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(a.thinking, "Step 1");
        assert_eq!(a.content, "Hello");
        assert_eq!(a.tool_calls[0].id, "toolu_1");
        assert_eq!(a.tool_calls[0].arguments, "{\"k\":1}");
        assert_eq!(a.usage.input_tokens, Some(21));
        assert_eq!(a.usage.output_tokens, Some(14));

        let gemini_sse = "data: {\"modelVersion\":\"gemini-2.5-pro\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Reasoning\",\"thought\":true},{\"text\":\"Answer\"},{\"functionCall\":{\"name\":\"fetch\",\"args\":{\"url\":\"https://api.vicanso.dev\"}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":9,\"candidatesTokenCount\":11,\"thoughtsTokenCount\":4,\"totalTokenCount\":24}}\n\n";
        let g = parse_llm_sse_events(&present::sse_events(gemini_sse), None, None).unwrap();
        assert_eq!(g.provider, LlmProvider::Gemini);
        assert_eq!(g.model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(g.thinking, "Reasoning");
        assert_eq!(g.content, "Answer");
        assert_eq!(g.tool_calls[0].name, "fetch");
        assert_eq!(g.usage.reasoning_tokens, Some(4));

        let non_llm = "event: ping\ndata: {\"ok\":true}\n\n";
        assert!(parse_llm_sse_events(&present::sse_events(non_llm), None, None).is_none());
    }

    #[test]
    fn lazy_sse_frames_borrow_single_lines_join_multiline_and_handle_nulls_and_extras() {
        let stream = concat!(
            ": keep-alive\n\n",
            "event: custom\r\n",
            "data: {\"id\":1,\"extra\":{\"nested\":[1,2]},\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4.1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hi\\n\",\"reasoning_content\":null,\"tool_calls\":null},\"finish_reason\":null},{\"ignored\":true}]}\r\n\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"there\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"!\",\"unknown_flag\":true},\"finish_reason\":\"stop\"}]}"
        );
        let frames: Vec<SseFrame<'_>> = SseFrameIter::new(stream).collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].event, "custom");
        assert!(matches!(frames[0].data, Cow::Borrowed(_)));
        assert_eq!(frames[1].event, "message");
        assert!(matches!(frames[1].data, Cow::Owned(_)));
        assert!(frames[1].data.contains('\n'));
        assert!(matches!(frames[2].data, Cow::Borrowed(_)));

        let headers = vec![(
            "content-type".into(),
            "Text/Event-Stream; charset=utf-8".into(),
        )];
        let body = concat!(
            "data: {\"extra_top\":42,\"object\":\"chat.completion.chunk\",\"model\":\"gpt-4.1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\\n\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"world\"},\"finish_reason\":\"stop\"}],\"usage\":{\"input_tokens\":3,\"output_tokens\":7,\"output_tokens_details\":{\"reasoning_tokens\":2},\"total_tokens\":10}}\n\n",
            "data: [DONE]\n\n"
        );
        let parsed = parse_llm_sse_body(&headers, body.as_bytes(), None, None).unwrap();
        assert_eq!(parsed.content, "Hello\nworld");
        assert_eq!(parsed.model.as_deref(), Some("gpt-4.1"));
        assert_eq!(parsed.finish_reason.as_deref(), Some("stop"));
        assert_eq!(parsed.usage.input_tokens, Some(3));
        assert_eq!(parsed.usage.output_tokens, Some(7));
        assert_eq!(parsed.usage.reasoning_tokens, Some(2));
        assert_eq!(parsed.usage.total_tokens, Some(10));
    }
}
