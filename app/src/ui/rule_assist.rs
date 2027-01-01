#[allow(unused_imports)]
use super::*;

#[derive(Clone, PartialEq)]
pub(crate) struct RuleLineItem {
    pub(crate) line_idx: usize,
    pub(crate) commented: bool,
    pub(crate) valid: bool,
    pub(crate) preview: String,
    pub(crate) raw: String,
}

fn uncommented_rule(raw: &str) -> &str {
    raw.trim().trim_start_matches('#').trim_start()
}

pub(crate) fn collect_rule_lines(rules: &str) -> Vec<RuleLineItem> {
    rules
        .lines()
        .enumerate()
        .filter_map(|(line_idx, raw_line)| {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let commented = trimmed.starts_with('#');
            let source = if commented {
                uncommented_rule(raw_line)
            } else {
                trimmed
            };
            let valid = !source.is_empty() && crate::rules::parse_single_rule(source).is_some();
            let preview = if source.is_empty() { trimmed } else { source }.to_string();
            Some(RuleLineItem {
                line_idx,
                commented,
                valid,
                preview,
                raw: raw_line.to_string(),
            })
        })
        .collect()
}

/// Toggles a leading `# ` comment marker on the specified 0-based line index.
pub(crate) fn toggle_rule_line_comment(rules: &str, target_idx: usize) -> String {
    let mut lines: Vec<String> = rules.lines().map(str::to_string).collect();
    if let Some(line) = lines.get_mut(target_idx) {
        let trimmed_start = line.trim_start();
        let indent = &line[..line.len() - trimmed_start.len()];
        if let Some(rest) = trimmed_start.strip_prefix("# ") {
            *line = format!("{indent}{rest}");
        } else if let Some(rest) = trimmed_start.strip_prefix('#') {
            *line = format!("{indent}{}", rest.trim_start());
        } else if !trimmed_start.is_empty() {
            *line = format!("{indent}# {trimmed_start}");
        }
    }
    lines.join("\n")
}

/// Replaces the specified 0-based line index with `replacement`.
pub(crate) fn replace_rule_line(rules: &str, target_idx: usize, replacement: &str) -> String {
    let clean = replacement.trim();
    let mut lines: Vec<String> = rules.lines().map(str::to_string).collect();
    if let Some(slot) = lines.get_mut(target_idx) {
        *slot = clean.to_string();
        lines.join("\n")
    } else if rules.trim().is_empty() {
        clean.to_string()
    } else {
        format!("{rules}\n{clean}")
    }
}

/// Removes the specified 0-based line index from the rules text.
pub(crate) fn remove_rule_line(rules: &str, target_idx: usize) -> String {
    rules
        .lines()
        .enumerate()
        .filter(|(idx, _)| *idx != target_idx)
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn clean_draft_path(path_prefix: &str) -> String {
    if path_prefix == "/" || path_prefix == "*" {
        String::new()
    } else {
        path_prefix.to_string()
    }
}

fn format_bps_for_input(bps: u64) -> String {
    if (bps * 8).is_multiple_of(1000) {
        format!("{}kbps", (bps * 8) / 1000)
    } else {
        format!("{bps}bps")
    }
}

struct RuleDraftParts {
    kind: u8,
    mode: Option<bool>,
    host: String,
    path: String,
    op: String,
    req_body: String,
    req_header: String,
    from: String,
    to: String,
}

impl RuleDraftParts {
    fn mode(mut self, m: bool) -> Self {
        self.mode = Some(m);
        self
    }
}

fn dp(
    kind: u8,
    host: String,
    path: &str,
    cond: Option<&crate::rules::ReqCond>,
    from: String,
    to: String,
) -> RuleDraftParts {
    RuleDraftParts {
        kind,
        mode: None,
        host,
        path: clean_draft_path(path),
        op: cond.and_then(|c| c.op.clone()).unwrap_or_default(),
        req_body: cond.and_then(|c| c.body.clone()).unwrap_or_default(),
        req_header: cond
            .map(crate::rules::ReqCond::format_header_spec)
            .unwrap_or_default(),
        from,
        to,
    }
}

fn path_str(p: Option<std::path::PathBuf>) -> String {
    p.map(|v| v.display().to_string()).unwrap_or_default()
}

fn rm_val(remove: bool, value: String) -> String {
    if remove { String::new() } else { value }
}

fn opt_u16(v: Option<u16>) -> String {
    v.map_or(String::new(), |n| n.to_string())
}

fn json_val(remove: bool, value: &serde_json::Value) -> String {
    if remove {
        String::new()
    } else {
        serde_json::to_string(value).unwrap_or_default()
    }
}

fn rewrite_rule_parts(rule: crate::rules::Rule) -> Option<RuleDraftParts> {
    use crate::rules::Rule;
    Some(match rule {
        Rule::Replace {
            host,
            path_prefix: p,
            response,
            from,
            to,
            cond,
        } => dp(0, host, &p, Some(&cond), from, to).mode(response),
        Rule::WsReplace {
            host,
            path_prefix: p,
            direction,
            from,
            to,
        } => dp(17, host, &p, None, from, to)
            .mode(matches!(direction, crate::rules::WsDirection::Res)),
        Rule::MapRemote {
            host,
            path_prefix: p,
            url,
            cond,
        } => dp(1, host, &p, Some(&cond), url, String::new()),
        Rule::MapLocal {
            host,
            path_prefix: p,
            file,
            status,
            cond,
            fallback,
            ..
        } => dp(2, host, &p, Some(&cond), path_str(file), opt_u16(status)).mode(fallback),
        Rule::ReplayHar {
            host,
            path_prefix: p,
            file,
            cond,
            fallback,
        } => dp(
            18,
            host,
            &p,
            Some(&cond),
            file.display().to_string(),
            String::new(),
        )
        .mode(fallback),
        Rule::Header {
            host,
            path_prefix: p,
            response,
            remove,
            name,
            value,
            cond,
        } => dp(6, host, &p, Some(&cond), name, rm_val(remove, value)).mode(response),
        Rule::Query {
            host,
            path_prefix: p,
            remove,
            name,
            value,
            cond,
        } => dp(7, host, &p, Some(&cond), name, rm_val(remove, value)),
        Rule::Json {
            host,
            path_prefix: p,
            response,
            remove,
            json_path,
            value,
            cond,
        } => dp(
            11,
            host,
            &p,
            Some(&cond),
            json_path,
            json_val(remove, &value),
        )
        .mode(response),
        _ => return None,
    })
}

fn break_parts(host: String, path: &str, cond: crate::rules::ReqCond) -> RuleDraftParts {
    let op_only = crate::rules::ReqCond {
        op: cond.op.clone(),
        header: None,
        body: None,
    };
    dp(
        4,
        host,
        path,
        Some(&op_only),
        cond.format_header_spec(),
        cond.body.unwrap_or_default(),
    )
}

fn break_res_parts(
    host: String,
    path: &str,
    req_cond: crate::rules::ReqCond,
    cond: crate::rules::BreakCondition,
) -> RuleDraftParts {
    dp(
        5,
        host,
        path,
        Some(&req_cond),
        cond.format_header_spec(),
        cond.body.unwrap_or_default(),
    )
}

fn cert_parts(
    mtls: bool,
    host: String,
    cert_path: std::path::PathBuf,
    key_path: Option<std::path::PathBuf>,
) -> RuleDraftParts {
    dp(
        10,
        host,
        "",
        None,
        cert_path.display().to_string(),
        path_str(key_path),
    )
    .mode(mtls)
}

fn traffic_rule_parts(rule: crate::rules::Rule) -> Option<RuleDraftParts> {
    use crate::rules::Rule;
    Some(match rule {
        Rule::Delay {
            host,
            path_prefix: p,
            response,
            delay,
            cond,
        } => dp(
            3,
            host,
            &p,
            Some(&cond),
            format!("{}ms", delay.as_millis()),
            String::new(),
        )
        .mode(response),
        Rule::Break {
            host,
            path_prefix: p,
            cond,
        } => break_parts(host, &p, cond),
        Rule::BreakResponse {
            host,
            path_prefix: p,
            req_cond,
            cond,
        } => break_res_parts(host, &p, req_cond, cond),
        Rule::Throttle {
            host,
            path_prefix: p,
            down_bps,
            up_bps,
        } => dp(
            9,
            host,
            &p,
            None,
            down_bps.map(format_bps_for_input).unwrap_or_default(),
            up_bps.map(format_bps_for_input).unwrap_or_default(),
        ),
        Rule::Cert {
            host,
            cert_path,
            key_path,
        } => cert_parts(false, host, cert_path, key_path),
        Rule::ClientCert {
            host,
            cert_path,
            key_path,
        } => cert_parts(true, host, cert_path, key_path),
        _ => return None,
    })
}

fn endpoint_rule_parts(rule: crate::rules::Rule) -> Option<RuleDraftParts> {
    use crate::rules::{HookPhase, Rule};
    Some(match rule {
        Rule::Cors {
            host,
            path_prefix: p,
        } => dp(8, host, &p, None, String::new(), String::new()),
        Rule::NoCache {
            host,
            path_prefix: p,
            cond,
        } => dp(12, host, &p, Some(&cond), String::new(), String::new()),
        Rule::Block {
            host,
            path_prefix: p,
            drop_conn,
            status,
            cond,
        } => {
            let from = if drop_conn {
                String::new()
            } else {
                status.to_string()
            };
            dp(13, host, &p, Some(&cond), from, String::new()).mode(drop_conn)
        }
        Rule::Resolve {
            host,
            target_host,
            port,
        } => dp(14, host, "", None, target_host, opt_u16(port)),
        Rule::Upstream {
            host,
            path_prefix: p,
            target,
            cond,
        } => dp(
            16,
            host,
            &p,
            Some(&cond),
            target.as_str().to_string(),
            String::new(),
        ),
        Rule::Hook {
            host,
            path_prefix: p,
            target,
            phase,
            timeout,
            cond,
            ..
        } => {
            let mut to = Vec::new();
            if matches!(phase, HookPhase::Both) {
                to.push("both".to_string());
            }
            if timeout.as_millis() != 2000 {
                to.push(format!("{}ms", timeout.as_millis()));
            }
            dp(
                15,
                host,
                &p,
                Some(&cond),
                target.display_target(),
                to.join(" "),
            )
            .mode(matches!(phase, HookPhase::Response))
        }
        _ => return None,
    })
}

fn parse_rule_draft_parts(raw_line: &str) -> Option<RuleDraftParts> {
    use crate::rules::Rule;
    let rule = crate::rules::parse_single_rule(uncommented_rule(raw_line))?;
    match &rule {
        Rule::Replace { .. }
        | Rule::WsReplace { .. }
        | Rule::MapRemote { .. }
        | Rule::MapLocal { .. }
        | Rule::ReplayHar { .. }
        | Rule::Header { .. }
        | Rule::Query { .. }
        | Rule::Json { .. } => rewrite_rule_parts(rule),
        Rule::Delay { .. }
        | Rule::Break { .. }
        | Rule::BreakResponse { .. }
        | Rule::Throttle { .. }
        | Rule::Cert { .. }
        | Rule::ClientCert { .. } => traffic_rule_parts(rule),
        _ => endpoint_rule_parts(rule),
    }
}

/// Parses one rule line into the full Quick Add Rule draft signals (including `req_body`/`req_header`).
pub(crate) fn fill_draft_signals_from_rule_line(
    raw_line: &str,
    draft: QuickRuleDraftSignals,
) -> bool {
    let Some(parts) = parse_rule_draft_parts(raw_line) else {
        return false;
    };
    draft.kind.set(parts.kind);
    if let Some(mode) = parts.mode {
        draft.modes.signal_for(parts.kind).set(mode);
    }
    draft.host.set(parts.host);
    draft.path.set(parts.path);
    draft.op.set(parts.op);
    draft.req_body.set(parts.req_body);
    draft.req_header.set(parts.req_header);
    draft.from.set(parts.from);
    draft.to.set(parts.to);
    true
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
/// Parses one rule line into the bottom 15-tab Quick Add Rule signals for quick editing.
pub(crate) fn fill_draft_from_rule_line(
    raw_line: &str,
    draft_kind: Signal<u8>,
    draft_host: Signal<String>,
    draft_path: Signal<String>,
    draft_op: Signal<String>,
    draft_from: Signal<String>,
    draft_to: Signal<String>,
    draft_modes: QuickRuleModeSignals,
) -> bool {
    let Some(parts) = parse_rule_draft_parts(raw_line) else {
        return false;
    };
    draft_kind.set(parts.kind);
    if let Some(mode) = parts.mode {
        draft_modes.signal_for(parts.kind).set(mode);
    }
    draft_host.set(parts.host);
    draft_path.set(parts.path);
    draft_op.set(parts.op);
    draft_from.set(parts.from);
    draft_to.set(parts.to);
    true
}

pub(crate) fn rule_filter_token_for_line(group_name: Option<&str>, line_no: usize) -> String {
    match group_name.map(str::trim).filter(|g| !g.is_empty()) {
        Some(group) if group.chars().any(char::is_whitespace) || group.contains('"') => {
            format!("rule:\"{}\":{line_no}", group.replace('"', "\\\""))
        }
        Some(group) => format!("rule:{group}:{line_no}"),
        None => format!("rule:{line_no}"),
    }
}

fn push_count_suffix(out: &mut String, count: usize, lang: Lang, zh: &str, en: &str) {
    if count > 0 {
        let s = present::format_thousands(count as u64);
        out.push_str(&match lang {
            Lang::Zh => format!(" · {s} {zh}"),
            Lang::En => format!(" · {s} {en}"),
        });
    }
}

fn format_rule_line_summary(
    items: &[RuleLineItem],
    group: Option<&str>,
    catalog: &FilterSuggestionsCatalog,
    lang: Lang,
) -> (String, bool) {
    let (mut active, mut commented, mut invalid, mut total_hits) = (0usize, 0usize, 0usize, 0usize);
    for item in items {
        if item.commented {
            commented += 1;
        } else if item.valid {
            active += 1;
            total_hits += catalog.hits_for_rule_line(group, item.line_idx + 1);
        } else {
            invalid += 1;
        }
    }
    let (active_s, hits_s) = (
        present::format_thousands(active as u64),
        present::format_thousands(total_hits as u64),
    );
    let mut text = match lang {
        Lang::Zh => format!("{active_s} 条规则 · 命中 {hits_s} 次"),
        Lang::En => {
            let r = if active == 1 { "rule" } else { "rules" };
            let h = if total_hits == 1 { "hit" } else { "hits" };
            format!("{active_s} {r} · {hits_s} {h}")
        }
    };
    push_count_suffix(&mut text, commented, lang, "条已注释", "disabled");
    push_count_suffix(&mut text, invalid, lang, "条语法有误", "invalid");
    (text, invalid > 0)
}

#[derive(Clone)]
struct StripCtx {
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
}

fn rule_line_summary_bar(
    target: RuleEditTarget,
    catalog: Signal<FilterSuggestionsCatalog>,
    manual_open: Signal<bool>,
    show_chips: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let parsed_lines = computed(move || collect_rule_lines(&target.current_text()));
    ui_row_between()
        .h(px(22.0))
        .px_1()
        .child(
            ui_xs(move || {
                let group = target.editing.get();
                let (summary, _) = parsed_lines.with(|items| {
                    catalog.with(|cat| {
                        format_rule_line_summary(items, group.as_deref(), cat, ui_lang(langs))
                    })
                });
                SharedString::from(summary)
            })
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .tabular_nums()
            .text_color(move || {
                let has_err =
                    parsed_lines.with(|items| items.iter().any(|it| !it.commented && !it.valid));
                ui_pick(has_err, status_warn_fg(), fg_muted())
            }),
        )
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .px_1p5()
                .gap_1()
                .on_press(move |_: &()| {
                    if show_chips() {
                        manual_open.set(false);
                        target.focused_line.set(None);
                    } else {
                        manual_open.set(true);
                    }
                })
                .child(
                    ui_xs(move || {
                        ui_pick(
                            show_chips(),
                            tr("收起", "Hide")(),
                            tr("管理单条", "Manage")(),
                        )
                    })
                    .number_of_lines(1)
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(fg_secondary()),
                )
                .child(ui_rotating_chevron(9.0, show_chips, || color(fg_muted()))),
        )
}

fn rule_chip_toggle_btn(
    item: ReadSignal<RuleLineItem>,
    ctx: &StripCtx,
    is_zero_hit: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (target, controls) = (ctx.target, ctx.controls.clone());
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "启用 / 注释此规则（#）",
            "Enable / comment this rule (#)",
        ))
        .child(
            toggle()
                .pressed(move || item.with(|it| !it.commented))
                .accessibility_label(tr_opt("启用或注释规则", "Toggle rule comment"))
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(RADIUS_SM))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .on_change(move |_: &bool| {
                    let idx = item.with(|it| it.line_idx);
                    let next = toggle_rule_line_comment(&target.current_text_untracked(), idx);
                    target.commit(&controls, next);
                })
                .child(
                    ui_mono_xs(move || {
                        SharedString::from(ui_pick(item.with(|it| it.commented), "#", "✓"))
                    })
                    .font_weight(FontWeight::BOLD)
                    .text_color(move || {
                        ui_pick(
                            item.with(|it| it.commented) || is_zero_hit(),
                            fg_muted(),
                            accent_blue_text(),
                        )
                    }),
                ),
        )
}

fn rule_is_proto(raw: &str) -> bool {
    matches!(
        crate::rules::parse_single_rule(uncommented_rule(raw)),
        Some(crate::rules::Rule::Proto { .. })
    )
}

fn fill_line_into_quick_editor(raw: &str, line_idx: usize, ctx: &StripCtx) {
    ctx.target.focused_line.set(None);
    if rule_is_proto(raw) {
        set_status(&ctx.controls, StatusMsg::ProtoEditInEditor);
        return;
    }
    if fill_draft_signals_from_rule_line(raw, ctx.draft) {
        ctx.draft.editing_line.set(Some(line_idx));
        ctx.quick_add_open.set(true);
    }
}

fn rule_chip_label(
    item: ReadSignal<RuleLineItem>,
    ctx: &StripCtx,
    is_zero_hit: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (langs, c) = (ui_langs(), ctx.clone());
    view()
        .flex_1()
        .min_w(px(0.0))
        .tooltip(ui_tooltip(move || -> SharedString {
            let lang = ui_lang(langs);
            if item.with(|it| !it.commented && !it.valid) {
                t(
                    lang,
                    "语法有误，请在上方文本编辑器中修改",
                    "Invalid syntax — edit in text editor above",
                )
            } else if item.with(|it| rule_is_proto(&it.raw)) {
                t(
                    lang,
                    "请在上方纯文本编辑器中修改 proto 规则",
                    "Edit proto rules in text editor above",
                )
            } else {
                t(
                    lang,
                    "点击回填到下方表单原地编辑此行",
                    "Fill rule into quick editor to update this line",
                )
            }
            .into()
        }))
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .w_full()
                .min_w(px(0.0))
                .h(move || scaled_px(18.0))
                .px_0p5()
                .justify_start()
                .on_press(move |_: &()| {
                    let (raw, line_idx) = item.with(|it| (it.raw.clone(), it.line_idx));
                    fill_line_into_quick_editor(&raw, line_idx, &c);
                })
                .child(
                    ui_mono_xs(move || {
                        SharedString::from(
                            item.with(|it| format!("#{} {}", it.line_idx + 1, it.preview)),
                        )
                    })
                    .text_overflow(EllipsizeMode::Tail)
                    .text_color(move || {
                        if item.with(|it| it.commented) || is_zero_hit() {
                            fg_muted()
                        } else if item.with(|it| !it.valid) {
                            status_err_fg()
                        } else {
                            fg_primary()
                        }
                    }),
                ),
        )
}

fn rule_chip_hit_badge(
    item: ReadSignal<RuleLineItem>,
    target: RuleEditTarget,
    hit_count: impl Fn() -> usize + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || item.with(|it| !it.commented && it.valid),
        move || {
            view()
                .flex_shrink_0()
                .tooltip(ui_tooltip(move || -> SharedString {
                    let lang = ui_lang(langs);
                    if hit_count() > 0 {
                        t(
                            lang,
                            "本会话命中次数（点击关闭面板并按此规则行过滤）",
                            "Session hits (click to filter by this rule line)",
                        )
                    } else {
                        t(lang, "本会话暂无命中", "0 hits in current session")
                    }
                    .into()
                }))
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .px_1()
                        .h(move || scaled_px(15.0))
                        .disabled(move || hit_count() == 0)
                        .on_press(move |_: &()| {
                            if hit_count() == 0 {
                                return;
                            }
                            let line_no = item.with(|it| it.line_idx + 1);
                            let group = target.editing.get_untracked();
                            target
                                .filter
                                .set(rule_filter_token_for_line(group.as_deref(), line_no));
                            target.filter_enabled.set(true);
                            target.panel_open.set(false);
                        })
                        .child(
                            ui_mono_xs(move || -> SharedString {
                                let c = hit_count();
                                if c > 0 {
                                    format!("×{}", present::format_thousands(c as u64)).into()
                                } else {
                                    "0".into()
                                }
                            })
                            .tabular_nums()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || {
                                ui_pick(hit_count() > 0, accent_blue_text(), fg_muted())
                            }),
                        ),
                )
        },
    )
}

fn rule_chip_remove_btn(item: ReadSignal<RuleLineItem>, ctx: &StripCtx) -> impl IntoElement {
    let (target, controls) = (ctx.target, ctx.controls.clone());
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "删除此规则行（需二次确认）",
            "Remove rule line (click twice)",
        ))
        .child(
            ui_timed_confirm_danger_button(ControlSize::Xs, "×", tr("删?", "Del?"), move || {
                let idx = item.with(|it| it.line_idx);
                let next = remove_rule_line(&target.current_text_untracked(), idx);
                target.commit(&controls, next);
            })
            .h(px(18.0))
            .min_w(px(18.0))
            .px_1()
            .accessibility_label(tr_opt("删除规则行", "Remove rule line")),
        )
}

fn rule_line_chip(
    item: ReadSignal<RuleLineItem>,
    ctx: StripCtx,
    catalog: Signal<FilterSuggestionsCatalog>,
) -> impl IntoElement {
    let target = ctx.target;
    let hit_count = move || {
        let line_no = item.with(|it| it.line_idx + 1);
        let group = target.editing.get();
        catalog.with(|cat| cat.hits_for_rule_line(group.as_deref(), line_no))
    };
    let is_zero_hit = move || item.with(|it| !it.commented && it.valid) && hit_count() == 0;
    let chip_colors = move || {
        let line_no = item.with(|it| it.line_idx + 1);
        if target.is_line_focused(line_no) {
            (status_warn_fg(), status_warn_bg())
        } else if item.with(|it| !it.commented && !it.valid) {
            (status_err_fg(), status_err_bg())
        } else if item.with(|it| it.commented) || is_zero_hit() {
            (border_control(), bg_control())
        } else {
            (accent_blue_border(), accent_blue_soft())
        }
    };
    ui_row()
        .h(px(ControlSize::Xs.height()))
        .max_w(px(300.0))
        .pl_1p5()
        .pr_1()
        .gap_1()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(move || chip_colors().0)
        .bg(move || chip_colors().1)
        .opacity(move || ui_pick(is_zero_hit(), 0.72_f32, 1.0_f32))
        .child(rule_chip_toggle_btn(item, &ctx, is_zero_hit))
        .child(rule_chip_label(item, &ctx, is_zero_hit))
        .child(rule_chip_hit_badge(item, target, hit_count))
        .child(rule_chip_remove_btn(item, &ctx))
}

fn rule_focused_banner(ctx: &StripCtx) -> impl IntoElement {
    let langs = ui_langs();
    let target = ctx.target;
    let focused_entry = computed(move || {
        collect_rule_lines(&target.current_text())
            .into_iter()
            .find(|it| target.is_line_focused(it.line_idx + 1))
            .map(|it| (it.line_idx, it.raw))
    });
    when(move || focused_entry.with(Option::is_some), {
        let c = ctx.clone();
        move || {
            let edit_ctx = c.clone();
            ui_banner(
                BadgeTone::Warn,
                ui_row_between()
                    .child(
                        ui_xs(move || -> SharedString {
                            let n = focused_entry.with(|o| o.as_ref().map_or(0, |(i, _)| i + 1));
                            match ui_lang(langs) {
                                Lang::Zh => format!("已定位到第 {n} 行（已在下方置顶高亮）"),
                                Lang::En => format!("Focused rule line #{n} (pinned below)"),
                            }
                            .into()
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(status_warn_fg()),
                    )
                    .child(
                        ui_row()
                            .flex_shrink_0()
                            .gap_1()
                            .child(
                                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                                    .px_1p5()
                                    .hover(|s| s.bg(status_warn_bg_hover()))
                                    .on_press(move |_: &()| {
                                        if let Some((idx, raw)) = focused_entry.get() {
                                            fill_line_into_quick_editor(&raw, idx, &edit_ctx);
                                        }
                                    })
                                    .child(
                                        ui_xs(tr("编辑此行", "Edit line"))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(status_warn_fg()),
                                    ),
                            )
                            .child(
                                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                                    .hover(|s| s.bg(status_warn_bg_hover()))
                                    .accessibility_label(tr_opt(
                                        "清除定位高亮",
                                        "Clear focus highlight",
                                    ))
                                    .on_press(move |_: &()| target.focused_line.set(None))
                                    .child(ui_xs("×").text_color(status_warn_fg())),
                            ),
                    ),
            )
            .px_2()
            .py_1()
        }
    })
}

pub(crate) fn rule_line_strip(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
) -> impl IntoElement {
    let catalog = filter_catalog_context();
    let manual_open = signal(false);
    let show_chips = move || manual_open.get() || target.focused_line.with(Option::is_some);
    let items = move || {
        let mut all = collect_rule_lines(&target.current_text());
        all.sort_by_key(|it| !target.is_line_focused(it.line_idx + 1));
        all
    };
    let ctx = StripCtx {
        target,
        controls,
        draft,
        quick_add_open,
    };
    when(
        move || !items().is_empty(),
        move || {
            let chips_ctx = ctx.clone();
            ui_col()
                .w_full()
                .gap_1p5()
                .child(rule_line_summary_bar(
                    target,
                    catalog,
                    manual_open,
                    show_chips,
                ))
                .child(rule_focused_banner(&ctx))
                .child(when(show_chips, move || {
                    let row_ctx = chips_ctx.clone();
                    scroll().w_full().max_h(px(76.0)).child(
                        view().w_full().flex_row().flex_wrap().gap_1().child(each(
                            items,
                            |item| item.line_idx,
                            move |item, _| rule_line_chip(item, row_ctx.clone(), catalog),
                        )),
                    )
                }))
        },
    )
}
