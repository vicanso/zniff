//! Session query parsing, clause evaluation, and deferred spill filter plans.

use std::time::SystemTime;

#[cfg(test)]
use super::Session;
#[cfg(test)]
use super::facets::FilteredStats;
use super::filter_terms::{
    ClientIpTerm, GrpcTerm, HeaderTerm, METHODS, RuleTerm, StatusMatch, body_group_matches,
    body_groups_match, comment_has_repeat_id, content_type_matches, host_matches,
    normalize_filter_pipes, path_prefix_matches, split_filter_words, split_or_terms, u64_eq_digits,
};
use super::spill::{SpillIo, SpillStore};
use super::{Flow, FlowColor, Message, SLOW_AFTER, contains_ascii_ignore_case};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorTerm {
    Any,
    Named(FlowColor),
}

impl ColorTerm {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("any")
            || trimmed == "*"
            || trimmed == "任意"
            || trimmed == "全部"
        {
            Some(Self::Any)
        } else {
            FlowColor::parse(trimmed).map(Self::Named)
        }
    }

    fn matches(self, flow: &Flow) -> bool {
        match self {
            Self::Any => flow.color().is_some(),
            Self::Named(target) => flow.flow_color() == Some(target),
        }
    }
}

fn flow_matches_color_group(flow: &Flow, group: &[Option<ColorTerm>]) -> bool {
    group
        .iter()
        .any(|term| term.is_some_and(|color| color.matches(flow)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FlowQuery {
    stages: Vec<FlowStage>,
}

impl FlowQuery {
    pub(super) fn parse(filter: &str) -> Self {
        let stages = filter
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(FlowStage::parse)
            .collect();
        Self { stages }
    }

    pub(super) fn needs_body(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.pos.bodies.is_empty() || !stage.neg.bodies.is_empty())
    }

    pub(super) fn needs_op(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.pos.ops.is_empty() || !stage.neg.ops.is_empty())
    }

    pub(super) fn needs_marker(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| !stage.pos.marks.is_empty() || !stage.neg.marks.is_empty())
    }

    #[inline(always)]
    pub(super) fn matches_meta(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        now: &mut Option<SystemTime>,
    ) -> bool {
        self.stages
            .iter()
            .all(|stage| stage.matches_meta(flow, active_marker, now))
    }

    pub(super) fn matches_payload(
        &self,
        path: &str,
        req: &[u8],
        res: &[u8],
        messages: &[Message],
    ) -> bool {
        self.stages
            .iter()
            .all(|stage| stage.matches_payload(path, req, res, messages))
    }

    pub(super) fn matches(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        spill: &SpillStore,
        now: &mut Option<SystemTime>,
    ) -> bool {
        if !self.matches_meta(flow, active_marker, now) {
            return false;
        }
        if !self.needs_body() && !self.needs_op() {
            return true;
        }
        let req_owned = flow.request_spill.and_then(|sref| spill.read(sref));
        let res_owned = flow.response_spill.and_then(|sref| spill.read(sref));
        let req = req_owned.as_deref().unwrap_or(&flow.request_body);
        let res = res_owned.as_deref().unwrap_or(&flow.response_body);
        self.matches_payload(&flow.path, req, res, &flow.messages)
    }
}

#[cfg(test)]
pub(super) fn session_filtered_stats(session: &Session, filter: &str) -> FilteredStats {
    let query = FlowQuery::parse(filter);
    let mut current_marker: Option<&str> = None;
    let mut now = None;
    let matching: Vec<&Flow> = session
        .flows
        .iter()
        .filter(|flow| {
            if flow.is_marker() {
                current_marker = Some(flow.path.as_str());
            }
            query.matches(flow, current_marker, &session.spill, &mut now)
        })
        .collect();
    FilteredStats::from_flows(matching)
}

pub(super) enum BodySource {
    Empty,
    Memory(Vec<u8>),
    File(SpillIo),
}

impl BodySource {
    fn read(&self) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Self::Empty => std::borrow::Cow::Borrowed(&[]),
            Self::Memory(bytes) => std::borrow::Cow::Borrowed(bytes),
            Self::File(io) => std::borrow::Cow::Owned(io.read()),
        }
    }
}

pub(super) enum PlanItem {
    Ready {
        id: u64,
        started: SystemTime,
    },
    Probe {
        id: u64,
        started: SystemTime,
        path: String,
        req: BodySource,
        res: BodySource,
        messages: Vec<Message>,
    },
}

enum FilterPlanInner {
    ReadyOnly(Vec<(u64, Option<SystemTime>)>),
    Deferred {
        query: FlowQuery,
        items: Vec<PlanItem>,
    },
}

/// Metadata matches plus spill probes. [`FilterPlan::finish`] runs outside the session lock.
pub struct FilterPlan(FilterPlanInner);

impl FilterPlan {
    pub(super) fn ready_only(out: Vec<(u64, Option<SystemTime>)>) -> Self {
        Self(FilterPlanInner::ReadyOnly(out))
    }

    pub(super) fn deferred(query: FlowQuery, items: Vec<PlanItem>) -> Self {
        Self(FilterPlanInner::Deferred { query, items })
    }

    pub fn finish(self) -> Vec<(u64, Option<SystemTime>)> {
        match self.0 {
            FilterPlanInner::ReadyOnly(out) => out,
            FilterPlanInner::Deferred { query, items } => {
                let mut previous = None;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let (id, started, matched) = match item {
                        PlanItem::Ready { id, started } => (id, started, true),
                        PlanItem::Probe {
                            id,
                            started,
                            path,
                            req,
                            res,
                            messages,
                        } => {
                            let req = req.read();
                            let res = res.read();
                            let matched = query.matches_payload(&path, &req, &res, &messages);
                            (id, started, matched)
                        }
                    };
                    if !matched {
                        continue;
                    }
                    out.push((id, previous));
                    previous = Some(started);
                }
                out
            }
        }
    }
}

fn join_comma_or_tokens(normalized: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut join_next = false;
    for raw in split_filter_words(normalized) {
        if raw == "," {
            join_next = true;
            continue;
        }
        if let Some(rest) = raw.strip_prefix(',') {
            if let Some(last) = tokens.last_mut() {
                last.push(',');
                last.push_str(rest);
            } else if !rest.is_empty() {
                tokens.push(rest.to_string());
            }
            join_next = raw.ends_with(',');
            continue;
        }
        if join_next {
            if let Some(last) = tokens.last_mut() {
                if !last.ends_with(',') {
                    last.push(',');
                }
                last.push_str(&raw);
            } else {
                tokens.push(raw);
            }
            join_next = tokens.last().is_some_and(|t| t.ends_with(','));
            continue;
        }
        join_next = raw.ends_with(',');
        tokens.push(raw);
    }
    tokens
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FilterClauseSet {
    hosts: Vec<String>,
    client_ips: Vec<ClientIpTerm>,
    path_prefixes: Vec<String>,
    methods: Vec<String>,
    statuses: Vec<StatusMatch>,
    grpcs: Vec<Vec<GrpcTerm>>,
    content_types: Vec<String>,
    bodies: Vec<Vec<String>>,
    headers: Vec<Vec<HeaderTerm>>,
    comments: Vec<Vec<String>>,
    repeats: Vec<Vec<String>>,
    ops: Vec<Vec<String>>,
    rules: Vec<Vec<RuleTerm>>,
    marks: Vec<Vec<String>>,
    colors: Vec<Vec<Option<ColorTerm>>>,
}

impl FilterClauseSet {
    fn try_parse_keyed(&mut self, token: &str, is_neg: bool) -> bool {
        if self.try_parse_endpoint_keyed(token) {
            return true;
        }
        self.try_parse_payload_and_meta_keyed(token, is_neg)
    }

    fn try_parse_endpoint_keyed(&mut self, token: &str) -> bool {
        if let Some(rest) = token
            .strip_prefix("host:")
            .or_else(|| token.strip_prefix("domain:"))
        {
            self.hosts.extend(split_or_terms(rest));
            return true;
        }
        if let Some(rest) = token
            .strip_prefix("ip:")
            .or_else(|| token.strip_prefix("client:"))
            .or_else(|| token.strip_prefix("app:"))
            .or_else(|| token.strip_prefix("proc:"))
        {
            self.client_ips
                .extend(split_or_terms(rest).into_iter().map(ClientIpTerm::parse));
            return true;
        }
        if let Some(rest) = token.strip_prefix("path:") {
            self.path_prefixes.extend(split_or_terms(rest));
            return true;
        }
        if let Some(rest) = token.strip_prefix("method:") {
            for item in split_or_terms(rest) {
                let upper = item.to_ascii_uppercase();
                if !self.methods.contains(&upper) {
                    self.methods.push(upper);
                }
            }
            return true;
        }
        if let Some(rest) = token.strip_prefix("status:") {
            for item in split_or_terms(rest) {
                if let Some(status) = StatusMatch::parse(&item)
                    && !self.statuses.contains(&status)
                {
                    self.statuses.push(status);
                }
            }
            return true;
        }
        if let Some(rest) = token.strip_prefix("grpc:") {
            let group = split_or_terms(rest)
                .into_iter()
                .map(|term| GrpcTerm::parse(&term))
                .collect();
            self.grpcs.push(group);
            return true;
        }
        false
    }

    fn try_parse_payload_and_meta_keyed(&mut self, token: &str, is_neg: bool) -> bool {
        if let Some(rest) = token
            .strip_prefix("note:")
            .or_else(|| token.strip_prefix("comment:"))
        {
            self.comments.push(split_or_terms(rest));
            return true;
        }
        if let Some(rest) = token.strip_prefix("repeat:") {
            let raw_terms = split_or_terms(rest);
            if raw_terms.is_empty() {
                self.repeats.push(Vec::new());
            } else {
                let group: Vec<String> = raw_terms
                    .into_iter()
                    .map(|term| term.trim_start_matches('#').to_string())
                    .filter(|term| !term.is_empty())
                    .collect();
                if !is_neg || !group.is_empty() {
                    self.repeats.push(group);
                }
            }
            return true;
        }
        if let Some(rest) = token
            .strip_prefix("op:")
            .or_else(|| token.strip_prefix("gql:"))
            .or_else(|| token.strip_prefix("operation:"))
        {
            self.ops.push(split_or_terms(rest));
            return true;
        }
        if let Some(rest) = token.strip_prefix("rule:") {
            let group = split_or_terms(rest)
                .into_iter()
                .map(|term| RuleTerm::parse(&term))
                .collect();
            self.rules.push(group);
            return true;
        }
        if let Some(rest) = token.strip_prefix("mark:") {
            self.marks.push(split_or_terms(rest));
            return true;
        }
        if let Some(rest) = token.strip_prefix("color:") {
            let terms = split_or_terms(rest);
            if terms.is_empty() {
                self.colors.push(vec![Some(ColorTerm::Any)]);
            } else {
                self.colors
                    .push(terms.into_iter().map(|t| ColorTerm::parse(&t)).collect());
            }
            return true;
        }
        if let Some(keyword) = token.strip_prefix("body:") {
            let group = split_or_terms(keyword);
            if !group.is_empty() {
                self.bodies.push(group);
            }
            return true;
        }
        if let Some(keyword) = token.strip_prefix("header:") {
            let group: Vec<HeaderTerm> = split_or_terms(keyword)
                .into_iter()
                .map(|term| HeaderTerm::parse(&term))
                .collect();
            if !group.is_empty() {
                self.headers.push(group);
            }
            return true;
        }
        if let Some(kind) = token
            .strip_prefix("type:")
            .or_else(|| token.strip_prefix("ct:"))
        {
            self.content_types.extend(split_or_terms(kind));
            return true;
        }
        false
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FlowStage {
    texts: Vec<Vec<String>>,
    excludes: Vec<String>,
    pinned_only: bool,
    unpinned_only: bool,
    slow_only: bool,
    neg_slow_only: bool,
    pos: FilterClauseSet,
    neg: FilterClauseSet,
}

fn flow_matches_mark_group(flow: &Flow, active_marker: Option<&str>, group: &[String]) -> bool {
    if group.is_empty() {
        return flow.is_marker();
    }
    let label = if flow.is_marker() {
        Some(flow.path.as_str())
    } else {
        active_marker
    };
    label.is_some_and(|text| {
        group
            .iter()
            .any(|keyword| contains_ascii_ignore_case(text, keyword))
    })
}

fn flow_matches_comment_group(flow: &Flow, group: &[String]) -> bool {
    if group.is_empty() {
        !flow.comment.is_empty()
    } else {
        !flow.comment.is_empty()
            && group
                .iter()
                .any(|keyword| contains_ascii_ignore_case(&flow.comment, keyword))
    }
}

fn flow_matches_repeat_group(flow: &Flow, group: &[String]) -> bool {
    if group.is_empty() {
        contains_ascii_ignore_case(&flow.comment, "repeat:")
    } else {
        group.iter().any(|target| {
            u64_eq_digits(flow.id, target) || comment_has_repeat_id(&flow.comment, target)
        })
    }
}

fn flow_matches_rule_group(flow: &Flow, group: &[RuleTerm]) -> bool {
    if group.is_empty() {
        !flow.rule_hits.is_empty() || !flow.rule_hit.is_empty()
    } else {
        group.iter().any(|term| term.matches(flow))
    }
}

fn flow_matches_grpc_group(flow: &Flow, group: &[GrpcTerm]) -> bool {
    if group.is_empty() {
        crate::grpc::is_grpc_flow(flow)
    } else {
        group.iter().any(|term| term.matches(flow))
    }
}

fn flow_matches_ops_group(
    ops: &[String],
    kinds: &[crate::graphql_inspect::GraphqlOpKind],
    group: &[String],
) -> bool {
    let any_gql = !ops.is_empty() || !kinds.is_empty();
    if !any_gql {
        return false;
    }
    if group.is_empty() {
        return true;
    }
    group.iter().any(|pat| {
        if let Some(kind) = crate::graphql_inspect::GraphqlOpKind::parse(pat) {
            return kinds.contains(&kind);
        }
        crate::rules::op_matches(pat, ops)
    })
}

impl FlowStage {
    fn parse(filter: &str) -> Self {
        let normalized = normalize_filter_pipes(filter);
        let mut query = Self::default();
        for token in join_comma_or_tokens(&normalized) {
            let lower = token.to_ascii_lowercase();
            if lower == "pin:" {
                query.pinned_only = true;
            } else if lower == "slow:" {
                query.slow_only = true;
            } else if let Some(keyword) = lower.strip_prefix("mute:") {
                query.excludes.extend(split_or_terms(keyword));
            } else if let Some(neg) = lower.strip_prefix('-') {
                query.parse_negated(neg);
            } else if !query.pos.try_parse_keyed(&lower, false) {
                query.parse_bare(&token, &lower);
            }
        }
        query
    }

    fn parse_negated(&mut self, neg: &str) {
        if neg.is_empty() {
            return;
        }
        if neg == "pin:" {
            self.unpinned_only = true;
        } else if neg == "slow:" {
            self.neg_slow_only = true;
        } else if !self.neg.try_parse_keyed(neg, true) && !neg.contains(':') {
            self.excludes.extend(split_or_terms(neg));
        }
    }

    fn parse_bare(&mut self, token: &str, lower: &str) {
        let parts: Vec<&str> = token
            .split(['|', ','])
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if !parts.is_empty()
            && parts.iter().all(|part| {
                METHODS
                    .iter()
                    .any(|method| method.eq_ignore_ascii_case(part))
            })
        {
            for part in parts {
                let upper = part.to_ascii_uppercase();
                if !self.pos.methods.contains(&upper) {
                    self.pos.methods.push(upper);
                }
            }
            return;
        }
        if !parts.is_empty() && parts.iter().all(|part| StatusMatch::parse(part).is_some()) {
            for part in parts {
                if let Some(status) = StatusMatch::parse(part)
                    && !self.pos.statuses.contains(&status)
                {
                    self.pos.statuses.push(status);
                }
            }
            return;
        }
        let group = split_or_terms(lower);
        if !group.is_empty() {
            self.texts.push(group);
        }
    }

    fn matches_meta(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        now: &mut Option<SystemTime>,
    ) -> bool {
        self.matches_meta_flags_and_status(flow, active_marker, now)
            && self.matches_meta_endpoint(flow)
            && self.matches_meta_annotations_and_text(flow)
    }

    fn matches_meta_flags_and_status(
        &self,
        flow: &Flow,
        active_marker: Option<&str>,
        now: &mut Option<SystemTime>,
    ) -> bool {
        if (self.pinned_only && !flow.pinned) || (self.unpinned_only && flow.pinned) {
            return false;
        }
        if !self.pos.statuses.is_empty()
            && !self.pos.statuses.iter().any(|status| status.matches(flow))
        {
            return false;
        }
        if self.neg.statuses.iter().any(|status| status.matches(flow)) {
            return false;
        }
        if !self
            .pos
            .grpcs
            .iter()
            .all(|group| flow_matches_grpc_group(flow, group))
            || self
                .neg
                .grpcs
                .iter()
                .any(|group| flow_matches_grpc_group(flow, group))
        {
            return false;
        }
        if !self.pos.methods.is_empty()
            && !self
                .pos
                .methods
                .iter()
                .any(|method| flow.method.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if self
            .neg
            .methods
            .iter()
            .any(|method| flow.method.eq_ignore_ascii_case(method))
        {
            return false;
        }
        if self.slow_only || self.neg_slow_only {
            let end = flow
                .finished_at
                .unwrap_or_else(|| *now.get_or_insert_with(crate::clock::now));
            let slow = end
                .duration_since(flow.started)
                .is_ok_and(|elapsed| elapsed >= SLOW_AFTER);
            if (self.slow_only && !slow) || (self.neg_slow_only && slow) {
                return false;
            }
        }
        self.pos
            .marks
            .iter()
            .all(|group| flow_matches_mark_group(flow, active_marker, group))
            && !self
                .neg
                .marks
                .iter()
                .any(|group| flow_matches_mark_group(flow, active_marker, group))
    }

    fn matches_meta_endpoint(&self, flow: &Flow) -> bool {
        if !self.pos.hosts.is_empty()
            && !self
                .pos
                .hosts
                .iter()
                .any(|pattern| host_matches(&flow.host, pattern))
        {
            return false;
        }
        if self
            .neg
            .hosts
            .iter()
            .any(|pattern| host_matches(&flow.host, pattern))
        {
            return false;
        }
        if !self.pos.path_prefixes.is_empty()
            && !self
                .pos
                .path_prefixes
                .iter()
                .any(|prefix| path_prefix_matches(&flow.path, prefix))
        {
            return false;
        }
        if self
            .neg
            .path_prefixes
            .iter()
            .any(|prefix| path_prefix_matches(&flow.path, prefix))
        {
            return false;
        }
        if !self.pos.client_ips.is_empty()
            && !self
                .pos
                .client_ips
                .iter()
                .any(|ip| ip.matches(&flow.client_ip))
        {
            return false;
        }
        !self
            .neg
            .client_ips
            .iter()
            .any(|ip| ip.matches(&flow.client_ip))
    }

    fn matches_meta_annotations_and_text(&self, flow: &Flow) -> bool {
        if !self
            .pos
            .comments
            .iter()
            .all(|group| flow_matches_comment_group(flow, group))
            || self
                .neg
                .comments
                .iter()
                .any(|group| flow_matches_comment_group(flow, group))
        {
            return false;
        }
        if !self
            .pos
            .repeats
            .iter()
            .all(|group| flow_matches_repeat_group(flow, group))
            || self
                .neg
                .repeats
                .iter()
                .any(|group| flow_matches_repeat_group(flow, group))
        {
            return false;
        }
        if !self
            .pos
            .rules
            .iter()
            .all(|group| flow_matches_rule_group(flow, group))
            || self
                .neg
                .rules
                .iter()
                .any(|group| flow_matches_rule_group(flow, group))
        {
            return false;
        }
        if !self
            .pos
            .colors
            .iter()
            .all(|group| flow_matches_color_group(flow, group))
            || self
                .neg
                .colors
                .iter()
                .any(|group| flow_matches_color_group(flow, group))
        {
            return false;
        }
        if self.excludes.iter().any(|text| {
            contains_ascii_ignore_case(&flow.host, text)
                || contains_ascii_ignore_case(&flow.path, text)
        }) {
            return false;
        }
        if !self.texts.iter().all(|group| {
            group.iter().any(|text| {
                contains_ascii_ignore_case(&flow.host, text)
                    || contains_ascii_ignore_case(&flow.path, text)
                    || (!flow.client_ip.is_empty()
                        && contains_ascii_ignore_case(&flow.client_ip, text))
                    || (!flow.comment.is_empty() && contains_ascii_ignore_case(&flow.comment, text))
            })
        }) {
            return false;
        }
        if !self.pos.content_types.is_empty()
            && !content_type_matches(flow, &self.pos.content_types)
        {
            return false;
        }
        if !self.neg.content_types.is_empty() && content_type_matches(flow, &self.neg.content_types)
        {
            return false;
        }
        self.pos
            .headers
            .iter()
            .all(|group| group.iter().any(|term| term.matches(flow)))
            && !self
                .neg
                .headers
                .iter()
                .any(|group| group.iter().any(|term| term.matches(flow)))
    }

    fn matches_payload(&self, path: &str, req: &[u8], res: &[u8], messages: &[Message]) -> bool {
        if !self.pos.ops.is_empty() || !self.neg.ops.is_empty() {
            let ops = crate::present::graphql_operations(path, req);
            let kinds = crate::graphql_inspect::graphql_operation_kinds(path, req);
            if !self
                .pos
                .ops
                .iter()
                .all(|group| flow_matches_ops_group(&ops, &kinds, group))
                || self
                    .neg
                    .ops
                    .iter()
                    .any(|group| flow_matches_ops_group(&ops, &kinds, group))
            {
                return false;
            }
        }
        if !body_groups_match(req, res, messages, &self.pos.bodies) {
            return false;
        }
        !self
            .neg
            .bodies
            .iter()
            .any(|group| body_group_matches(req, res, messages, group))
    }
}
