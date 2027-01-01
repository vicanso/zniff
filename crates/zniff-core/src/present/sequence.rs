//! Multi-flow sequence diagram, timeline waterfall, and Mermaid formatting.

use std::time::SystemTime;

use crate::session::Flow;

use super::sequence_deps::analyze_flow_dependencies_and_stages;
use super::timing::{format_count, format_delta, format_duration, format_elapsed, is_slow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepKind {
    Redirect,
    Cookie,
    Token,
    QueryParam,
    BodyOrPath,
    Sequential,
}

impl DepKind {
    pub fn is_hard(self) -> bool {
        !matches!(self, Self::Sequential)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlowDependency {
    pub from_flow_id: u64,
    pub from_index: usize,
    pub kind: DepKind,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DependencyStage {
    pub stage_no: usize,
    pub start_ms: f64,
    pub end_ms: f64,
    pub offset_label: String,
    pub span_label: String,
    pub bar_indices: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SequenceStep {
    pub step_no: usize,
    pub flow_id: u64,
    pub method: String,
    pub host_idx: usize,
    pub is_request: bool,
    pub is_error: bool,
    pub label: String,
    pub note: String,
    pub active_hosts: Vec<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterfallBar {
    pub flow_id: u64,
    pub method: String,
    pub status: Option<u16>,
    pub failed: bool,
    pub slow: bool,
    pub host: String,
    pub target: String,
    pub comment: String,
    pub start_ms: f64,
    pub end_ms: f64,
    pub offset_label: String,
    pub duration_label: String,
    pub size_label: String,
    pub stage: usize,
    pub deps: Vec<FlowDependency>,
    pub on_critical_path: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SequenceDiagramData {
    pub hosts: Vec<String>,
    pub steps: Vec<SequenceStep>,
    pub bars: Vec<WaterfallBar>,
    pub stages: Vec<DependencyStage>,
    pub hard_dep_count: usize,
    pub mermaid: String,
    pub flowchart_mermaid: String,
}

/// Builds both the structured visual sequence/waterfall diagram data and the
/// Mermaid `sequenceDiagram` text from the given flows along the real timeline.
pub fn build_sequence_diagram_data(
    flows: &[&Flow],
    include_response: bool,
    include_query: bool,
) -> SequenceDiagramData {
    build_sequence_inner(flows, include_response, include_query, true)
}

/// Only the Mermaid `sequenceDiagram` text, skipping the dependency analysis
/// (which reads bodies and compares every pair). Used for large selections
/// whose preview is capped but whose copy must still cover every flow.
pub fn build_sequence_mermaid(
    flows: &[&Flow],
    include_response: bool,
    include_query: bool,
) -> String {
    build_sequence_inner(flows, include_response, include_query, false).mermaid
}

struct SequenceContext {
    participants: Vec<(String, String)>,
    flow_host_indices: Vec<usize>,
    flow_aliases: Vec<String>,
    flow_raw_targets: Vec<String>,
    flow_targets: Vec<String>,
    end_times: Vec<SystemTime>,
    bars: Vec<WaterfallBar>,
}

fn collect_sequence_context(
    sorted: &[&Flow],
    base_start: SystemTime,
    include_query: bool,
    lines: &mut Vec<String>,
) -> SequenceContext {
    let now = crate::clock::now();
    let mut participants: Vec<(String, String)> = Vec::new();
    let mut flow_host_indices = Vec::with_capacity(sorted.len());
    let mut flow_aliases = Vec::with_capacity(sorted.len());
    let mut flow_raw_targets = Vec::with_capacity(sorted.len());
    let mut flow_targets = Vec::with_capacity(sorted.len());
    let mut end_times = Vec::with_capacity(sorted.len());
    let mut bars = Vec::with_capacity(sorted.len());

    for flow in sorted {
        let host = resolve_flow_host(flow);
        let (host_idx, alias) = if let Some((idx, (_, existing))) = participants
            .iter()
            .enumerate()
            .find(|(_, (h, _))| h == &host)
        {
            (idx, existing.clone())
        } else {
            let idx = participants.len();
            let alias = format!("H{}", idx + 1);
            let label = format_mermaid_participant(&host);
            lines.push(format!("    participant {alias} as {label}"));
            participants.push((host.clone(), alias.clone()));
            (idx, alias)
        };
        flow_host_indices.push(host_idx);
        flow_aliases.push(alias);
        let target_raw = resolve_flow_target(flow, include_query);
        flow_raw_targets.push(target_raw.clone());
        flow_targets.push(sanitize_mermaid_text(&target_raw));
        let end_time = flow
            .finished_at
            .map(|fin| fin.max(flow.started))
            .unwrap_or(flow.started);
        end_times.push(end_time);

        let delta = flow.started.duration_since(base_start).unwrap_or_default();
        let start_ms = delta.as_secs_f64() * 1000.0;
        let dur_ms = end_time
            .duration_since(flow.started)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0;
        let end_ms = start_ms + dur_ms.max(1.0);
        let method_raw = if flow.method.trim().is_empty() {
            "GET".to_string()
        } else {
            flow.method.trim().to_string()
        };
        let res_bytes = flow.res_bytes();
        let size_label = if res_bytes > 0 {
            format_count(res_bytes as u64)
        } else {
            String::new()
        };
        bars.push(WaterfallBar {
            flow_id: flow.id,
            method: method_raw,
            status: flow.status,
            failed: flow.status.is_none() && flow.error.is_some(),
            slow: flow.finished_at.is_some() && is_slow(flow.started, flow.finished_at, now),
            host,
            target: target_raw,
            comment: flow.comment.trim().to_string(),
            start_ms,
            end_ms,
            offset_label: format!("+{}", format_delta(delta)),
            duration_label: format_elapsed(flow.started, flow.finished_at),
            size_label,
            stage: 1,
            deps: Vec::new(),
            on_critical_path: false,
        });
    }

    SequenceContext {
        participants,
        flow_host_indices,
        flow_aliases,
        flow_raw_targets,
        flow_targets,
        end_times,
        bars,
    }
}

fn compute_same_host_overlap(
    sorted: &[&Flow],
    host_indices: &[usize],
    end_times: &[SystemTime],
    include_response: bool,
) -> Vec<bool> {
    let mut overlap = vec![false; sorted.len()];
    if include_response {
        for i in 0..sorted.len() {
            for j in (i + 1)..sorted.len() {
                if host_indices[i] == host_indices[j] && sorted[j].started < end_times[i] {
                    overlap[i] = true;
                    overlap[j] = true;
                }
            }
        }
    }
    overlap
}

struct SequenceEmitState<'a> {
    active_depths: Vec<usize>,
    lines: &'a mut Vec<String>,
    include_response: bool,
    base_start: Option<SystemTime>,
    same_host_overlap: &'a [bool],
}

fn emit_sequence_events(
    sorted: &[&Flow],
    ctx: &SequenceContext,
    same_host_overlap: &[bool],
    base_start: SystemTime,
    include_response: bool,
    lines: &mut Vec<String>,
) -> Vec<SequenceStep> {
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum EventKind {
        Request,
        Response,
    }

    let mut events: Vec<(SystemTime, EventKind, usize)> =
        Vec::with_capacity(sorted.len() * if include_response { 2 } else { 1 });
    for (idx, flow) in sorted.iter().enumerate() {
        events.push((flow.started, EventKind::Request, idx));
        if include_response {
            events.push((ctx.end_times[idx], EventKind::Response, idx));
        }
    }
    events.sort_by_key(|(time, kind, idx)| (*time, *kind, *idx));

    let mut state = SequenceEmitState {
        active_depths: vec![0usize; ctx.participants.len()],
        lines,
        include_response,
        base_start: (sorted.len() > 1).then_some(base_start),
        same_host_overlap,
    };
    let mut steps = Vec::with_capacity(events.len());

    for (_, kind, idx) in events {
        let flow = sorted[idx];
        let step_no = steps.len() + 1;
        let step = match kind {
            EventKind::Request => emit_request_step(ctx, idx, flow, step_no, &mut state),
            EventKind::Response => emit_response_step(ctx, idx, flow, step_no, &mut state),
        };
        steps.push(step);
    }
    steps
}

fn emit_request_step(
    ctx: &SequenceContext,
    idx: usize,
    flow: &Flow,
    step_no: usize,
    state: &mut SequenceEmitState<'_>,
) -> SequenceStep {
    let host_idx = ctx.flow_host_indices[idx];
    if state.include_response {
        state.active_depths[host_idx] += 1;
    }
    let active_hosts: Vec<bool> = state.active_depths.iter().map(|&d| d > 0).collect();
    let alias = &ctx.flow_aliases[idx];
    let target = &ctx.flow_targets[idx];
    let raw_target = &ctx.flow_raw_targets[idx];
    let method_raw = if flow.method.trim().is_empty() {
        "GET"
    } else {
        flow.method.trim()
    };

    let comment = sanitize_mermaid_text(&flow.comment);
    if !comment.is_empty() {
        state
            .lines
            .push(format!("    Note over C,{alias}: {comment}"));
    }
    let method = sanitize_mermaid_text(method_raw);
    let act = if state.include_response { "+" } else { "" };
    let offset_suffix = match state.base_start {
        Some(base) => {
            let delta = flow.started.duration_since(base).unwrap_or_default();
            format!(" [+{}]", format_delta(delta))
        }
        None => String::new(),
    };
    let failed_without_res = flow.status.is_none() && flow.error.is_some();
    if failed_without_res {
        state.lines.push(format!(
            "    C-x{act}{alias}: {method} {target}{offset_suffix}"
        ));
    } else {
        state.lines.push(format!(
            "    C->>{act}{alias}: {method} {target}{offset_suffix}"
        ));
    }
    SequenceStep {
        step_no,
        flow_id: flow.id,
        method: method_raw.to_string(),
        host_idx,
        is_request: true,
        is_error: failed_without_res,
        label: format!("{method_raw} {raw_target}{offset_suffix}"),
        note: flow.comment.trim().to_string(),
        active_hosts,
    }
}

fn emit_response_step(
    ctx: &SequenceContext,
    idx: usize,
    flow: &Flow,
    step_no: usize,
    state: &mut SequenceEmitState<'_>,
) -> SequenceStep {
    let host_idx = ctx.flow_host_indices[idx];
    let active_hosts: Vec<bool> = state.active_depths.iter().map(|&d| d > 0).collect();
    state.active_depths[host_idx] = state.active_depths[host_idx].saturating_sub(1);
    let alias = &ctx.flow_aliases[idx];
    let target = &ctx.flow_targets[idx];
    let raw_target = &ctx.flow_raw_targets[idx];
    let method_raw = if flow.method.trim().is_empty() {
        "GET"
    } else {
        flow.method.trim()
    };
    let overlap = state.same_host_overlap[idx];
    let path_hint = if overlap {
        format!(" {target}")
    } else {
        String::new()
    };
    let raw_path_hint = if overlap {
        format!(" {raw_target}")
    } else {
        String::new()
    };
    let (label, is_error) = match flow.status {
        Some(code) => {
            let status_text = match http::StatusCode::from_u16(code)
                .ok()
                .and_then(|s| s.canonical_reason())
            {
                Some(reason) => format!("{code} {reason}"),
                None => code.to_string(),
            };
            let elapsed = flow
                .finished_at
                .and_then(|fin| fin.duration_since(flow.started).ok())
                .map(format_duration);
            let res_bytes = flow.res_bytes();
            let size = (res_bytes > 0).then(|| format_count(res_bytes as u64));
            let meta = match (elapsed, size) {
                (Some(e), Some(s)) => format!(" ({e}, {s})"),
                (Some(e), None) => format!(" ({e})"),
                (None, Some(s)) => format!(" ({s})"),
                (None, None) => String::new(),
            };
            state
                .lines
                .push(format!("    {alias}-->>-C: {status_text}{path_hint}{meta}"));
            (format!("{status_text}{raw_path_hint}{meta}"), code >= 400)
        }
        None if flow.error.is_some() => {
            let reason = sanitize_mermaid_text(flow.error.as_deref().unwrap_or(""));
            if reason.is_empty() {
                state
                    .lines
                    .push(format!("    {alias}--x-C: ERR{path_hint}"));
                (format!("ERR{raw_path_hint}"), true)
            } else {
                state
                    .lines
                    .push(format!("    {alias}--x-C: ERR{path_hint} ({reason})"));
                (format!("ERR{raw_path_hint} ({reason})"), true)
            }
        }
        None => {
            state
                .lines
                .push(format!("    {alias}-->>-C: ...{path_hint}"));
            (format!("...{raw_path_hint}"), false)
        }
    };
    SequenceStep {
        step_no,
        flow_id: flow.id,
        method: method_raw.to_string(),
        host_idx,
        is_request: false,
        is_error,
        label,
        note: String::new(),
        active_hosts,
    }
}

fn build_sequence_inner(
    flows: &[&Flow],
    include_response: bool,
    include_query: bool,
    analyze: bool,
) -> SequenceDiagramData {
    let mut lines = vec![
        "sequenceDiagram".to_string(),
        "    autonumber".to_string(),
        "    participant C as Client".to_string(),
    ];
    if flows.is_empty() {
        return SequenceDiagramData {
            hosts: Vec::new(),
            steps: Vec::new(),
            bars: Vec::new(),
            stages: Vec::new(),
            hard_dep_count: 0,
            mermaid: lines.join("\n"),
            flowchart_mermaid: "flowchart TD".to_string(),
        };
    }
    let mut sorted: Vec<&Flow> = flows.to_vec();
    sorted.sort_by_key(|flow| (flow.started, flow.id));
    let base_start = sorted[0].started;

    let mut ctx = collect_sequence_context(&sorted, base_start, include_query, &mut lines);
    let (stages, hard_dep_count, flowchart_mermaid) = if analyze {
        analyze_flow_dependencies_and_stages(&sorted, &mut ctx.bars)
    } else {
        (Vec::new(), 0, "flowchart TD".to_string())
    };
    let same_host_overlap = compute_same_host_overlap(
        &sorted,
        &ctx.flow_host_indices,
        &ctx.end_times,
        include_response,
    );
    let steps = emit_sequence_events(
        &sorted,
        &ctx,
        &same_host_overlap,
        base_start,
        include_response,
        &mut lines,
    );

    SequenceDiagramData {
        hosts: ctx.participants.into_iter().map(|(h, _)| h).collect(),
        steps,
        bars: ctx.bars,
        stages,
        hard_dep_count,
        mermaid: lines.join("\n"),
        flowchart_mermaid,
    }
}

/// Builds a Mermaid `sequenceDiagram` from the given flows, interleaving
/// request start and response finish timestamps along the real timeline so
/// concurrent/overlapping requests and lifeline activations (`+`/`-`) are visible.
#[cfg(test)]
pub fn mermaid_sequence_diagram(
    flows: &[&Flow],
    include_response: bool,
    include_query: bool,
) -> String {
    build_sequence_diagram_data(flows, include_response, include_query).mermaid
}

/// Wraps a Mermaid diagram string in a fenced Markdown code block.
pub fn mermaid_markdown_block(diagram: &str) -> String {
    format!("```mermaid\n{}\n```", diagram.trim_end())
}

pub fn resolve_flow_host(flow: &Flow) -> String {
    let trimmed = flow.host.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Some((_, rest)) = flow.url.split_once("://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
        let host = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority)
            .trim();
        if !host.is_empty() {
            return host.to_string();
        }
    } else {
        let raw = flow.url.trim();
        if !raw.is_empty() && !raw.starts_with('/') {
            let host = raw.split(['/', '?', '#']).next().unwrap_or("").trim();
            if !host.is_empty() {
                return host.to_string();
            }
        }
    }
    "unknown".to_string()
}

pub fn resolve_flow_target(flow: &Flow, include_query: bool) -> String {
    let raw: String = if !flow.path.trim().is_empty() {
        flow.path.trim().to_string()
    } else if let Some((_, rest)) = flow.url.split_once("://") {
        if let Some(idx) = rest.find('/') {
            rest[idx..].to_string()
        } else if let Some(idx) = rest.find(['?', '#']) {
            format!("/{}", &rest[idx..])
        } else {
            "/".to_string()
        }
    } else {
        "/".to_string()
    };
    let sliced = if include_query {
        raw.as_str()
    } else {
        raw.split(['?', '#']).next().unwrap_or(&raw)
    };
    if sliced.is_empty() {
        "/".to_string()
    } else if sliced.starts_with('/') || sliced.starts_with(':') {
        sliced.to_string()
    } else {
        format!("/{sliced}")
    }
}

fn format_mermaid_participant(host: &str) -> String {
    let clean = sanitize_mermaid_text(&host.replace('"', "'"));
    let clean = if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean
    };
    let simple = clean
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'));
    if simple {
        clean
    } else {
        format!("\"{clean}\"")
    }
}

pub(super) fn sanitize_mermaid_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = false;
    for ch in text.chars() {
        match ch {
            ';' => {
                out.push_str("#59;");
                prev_space = false;
            }
            '#' => {
                out.push_str("#35;");
                prev_space = false;
            }
            '\r' | '\n' | '\t' | ' ' => {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            }
            c if c.is_control() => {}
            c => {
                out.push(c);
                prev_space = false;
            }
        }
    }
    out.trim().to_string()
}
