//! Unified `+ Add rule` menu combining common examples and form-backed rule builders (E4).

#[allow(unused_imports)]
use super::*;

pub(crate) use zniff_core::rule_templates::{
    PROTO_RULE_TEMPLATE, QUICK_RULE_PRESETS, RuleTemplate, quick_rule_example,
};

/// Appends `rule_line` to `current` rules text without introducing extra blank lines.
pub(crate) fn append_template_rule(current: &str, rule_line: &str) -> String {
    let trimmed_line = rule_line.trim();
    if trimmed_line.is_empty() {
        return current.to_string();
    }
    let trimmed_current = current.trim_end_matches(['\r', '\n']);
    if trimmed_current.trim().is_empty() {
        trimmed_line.to_string()
    } else {
        format!("{trimmed_current}\n{trimmed_line}")
    }
}

/// Appends `rule_line` only when the exact trimmed line is not already present.
/// Returns `(next_text, added)`.
pub(crate) fn append_template_rule_checked(current: &str, rule_line: &str) -> (String, bool) {
    let trimmed_line = rule_line.trim();
    if trimmed_line.is_empty() {
        return (current.to_string(), false);
    }
    if current.lines().any(|line| line.trim() == trimmed_line) {
        return (current.to_string(), false);
    }
    (append_template_rule(current, trimmed_line), true)
}

fn append_template_and_notify(target: RuleEditTarget, controls: &Controls, rule_line: &str) {
    let (next, added) = append_template_rule_checked(&target.current_text_untracked(), rule_line);
    if added {
        target.commit(controls, next);
        set_status(
            controls,
            StatusMsg::TemplateRuleAdded(rule_line.to_string()),
        );
    } else {
        set_status(
            controls,
            StatusMsg::TemplateRuleAlreadyPresent(rule_line.to_string()),
        );
    }
}

fn rule_templates_menu_trigger(open: Signal<bool>) -> impl IntoElement {
    ui_toolbar_trigger(move || open.get())
        .h(move || scaled_chrome_px(ControlSize::Xs.height()))
        .px_1p5()
        .gap_1()
        .rounded(px(RADIUS_SM))
        .tooltip(label_tip_unless(
            open,
            "插入常用示例或按类型配置规则",
            "Use a common example or configure a rule by type",
        ))
        .child(
            ui_xs(tr("+ 添加规则", "+ Add rule"))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(accent_blue_text()),
        )
        .child(glyph_px(
            10.0,
            || Glyph::Chevron,
            || color(accent_blue_text()),
        ))
}

fn rule_templates_menu_body(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    open: Signal<bool>,
) -> impl IntoElement {
    let (langs, last_group, preset_c) = (
        ui_langs(),
        QUICK_KIND_GROUPS.len().saturating_sub(1),
        controls.clone(),
    );
    let list = ui_col()
        .w_full()
        .p_1p5()
        .gap_0p5()
        .child(ui_menu_group_label("常用示例", "Common Examples").pt_0p5())
        .children(QUICK_RULE_PRESETS.iter().copied().map(move |tpl| {
            rule_preset_menu_item(tpl, target, preset_c.clone(), draft, quick_add_open, open)
        }))
        .child(ui_menu_divider().my_1())
        .child(ui_menu_group_label("按类型配置", "Build by Type"))
        .children(
            QUICK_KIND_GROUPS
                .iter()
                .copied()
                .enumerate()
                .map(move |(idx, group)| {
                    let proto_ctx =
                        (idx == last_group).then_some((target, controls.clone(), langs));
                    rule_kind_form_group_section(group, draft, quick_add_open, open, proto_ctx)
                }),
        );
    view()
        .w(px(330.0))
        .max_w(move || px((window().width.0 - 16.0).max(160.0)))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 96.0).clamp(160.0, 360.0)))
                .child(list),
        )
}

/// Single unified `+ Add rule ▾` menu: common examples on top, typed form builders below.
pub(crate) fn rule_templates_menu(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
) -> impl IntoElement {
    let open = signal(false);
    ui_menu(open, Placement::Bottom, Align::End)
        .offset(px(4.0))
        .trigger(rule_templates_menu_trigger(open))
        .child(rule_templates_menu_body(
            target,
            controls,
            draft,
            quick_add_open,
            open,
        ))
}

fn apply_rule_preset_selection(
    tpl: RuleTemplate,
    target: RuleEditTarget,
    controls: &Controls,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    open: Signal<bool>,
) {
    if tpl.open_in_form {
        draft.editing_line.set(None);
        fill_draft_from_rule_line(
            tpl.rule_line,
            draft.kind,
            draft.host,
            draft.path,
            draft.op,
            draft.from,
            draft.to,
            draft.modes,
        );
        quick_add_open.set(true);
    } else {
        append_template_and_notify(target, controls, tpl.rule_line);
    }
    open.set(false);
}

fn rule_preset_header_row(tpl: RuleTemplate, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let badge = ui_badge(
        if tpl.open_in_form {
            tr("填表", "Form")
        } else {
            tr("一键", "Instant")
        },
        ui_pick(tpl.open_in_form, BadgeTone::Neutral, BadgeTone::Accent),
    );
    ui_row_between()
        .child(
            ui_row()
                .flex_shrink_0()
                .gap_1p5()
                .child(
                    text(move || SharedString::from(tpl.label(ui_lang(langs))))
                        .number_of_lines(1)
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(fg_primary()),
                )
                .child(badge),
        )
        .child(
            ui_mono_xs(tpl.rule_line)
                .flex_1()
                .min_w(px(0.0))
                .text_right()
                .text_overflow(EllipsizeMode::Tail)
                .text_color(accent_blue_text()),
        )
}

fn rule_preset_menu_item(
    tpl: RuleTemplate,
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    open: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    menu_item()
        .w_full()
        .px_2()
        .py_1()
        .gap_0p5()
        .rounded(px(RADIUS_MD))
        .flex_col()
        .items_start()
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_select(move || {
            apply_rule_preset_selection(tpl, target, &controls, draft, quick_add_open, open)
        })
        .child(rule_preset_header_row(tpl, langs))
        .child(
            ui_muted_xs(move || SharedString::from(tpl.description(ui_lang(langs))))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail),
        )
}

fn form_kind_menu_row(
    title: impl IntoElement,
    trailing: impl IntoElement,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    ui_menu_item_base()
        .h(move || scaled_px(26.0))
        .px_2()
        .justify_between()
        .on_select(on_select)
        .child(title)
        .child(trailing)
}

fn rule_kind_form_group_section(
    group: QuickKindGroup,
    draft: QuickRuleDraftSignals,
    quick_add_open: Signal<bool>,
    open: Signal<bool>,
    proto_ctx: Option<(RuleEditTarget, Arc<Controls>, Signal<Option<Lang>>)>,
) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_0p5()
        .child(ui_menu_group_label(group.title_zh, group.title_en))
        .children(group.items.iter().copied().map(move |item| {
            let (zh, en) = quick_kind_label(item.idx);
            form_kind_menu_row(
                control_text(tr(zh, en)).text_color(fg_primary()),
                ui_mono_xs(item.syntax).text_color(fg_muted()),
                move || {
                    switch_quick_kind(draft, item.idx);
                    quick_add_open.set(true);
                    open.set(false);
                },
            )
        }))
        .children(proto_ctx.into_iter().map(move |(target, controls, langs)| {
            form_kind_menu_row(
                control_text(move || SharedString::from(PROTO_RULE_TEMPLATE.label(ui_lang(langs))))
                    .text_color(fg_primary()),
                ui_row()
                    .gap_1()
                    .child(ui_muted_xs(tr("插入模板", "Insert template")))
                    .child(ui_mono_xs("proto").text_color(fg_muted())),
                move || {
                    append_template_and_notify(target, &controls, PROTO_RULE_TEMPLATE.rule_line);
                    open.set(false);
                },
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_templates_parse_all_lines_without_errors() {
        let mut buf = String::new();
        for tpl in QUICK_RULE_PRESETS
            .iter()
            .chain(std::iter::once(&PROTO_RULE_TEMPLATE))
        {
            buf = append_template_rule(&buf, tpl.rule_line);
        }
        assert_eq!(crate::rules::parse_rules(&buf).len(), 8);
        assert!(crate::rules::invalid_rule_lines(&buf).is_empty());
    }

    #[test]
    fn append_template_rule_handles_empty_and_trailing_newlines() {
        assert_eq!(append_template_rule("", "cors *"), "cors *");
        assert_eq!(append_template_rule("   \n", "cors *"), "cors *");
        assert_eq!(
            append_template_rule("delay * 100ms", "cors *"),
            "delay * 100ms\ncors *"
        );
        assert_eq!(
            append_template_rule("delay * 100ms\n\n", "cors *"),
            "delay * 100ms\ncors *"
        );
    }
}
