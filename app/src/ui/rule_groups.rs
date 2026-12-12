#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct RuleEditTarget {
    pub(crate) workspace: Signal<String>,
    pub(crate) groups: Signal<Vec<config::RuleGroup>>,
    pub(crate) editing: Signal<Option<String>>,
    pub(crate) focused_line: Signal<Option<(Option<String>, usize)>>,
    pub(crate) filter: Signal<String>,
    pub(crate) filter_enabled: Signal<bool>,
    pub(crate) panel_open: Signal<bool>,
}

impl RuleEditTarget {
    pub(crate) fn from_profiles(profiles: ProfileSignals) -> Self {
        Self {
            workspace: profiles.rules,
            groups: profiles.rule_groups,
            editing: profiles.editing_group,
            focused_line: profiles.focused_rule_line,
            filter: profiles.filter,
            filter_enabled: profiles.filter_enabled,
            panel_open: profiles.panel_open,
        }
    }

    pub(crate) fn is_line_focused(&self, line_no: usize) -> bool {
        let editing = self.editing.get();
        self.focused_line.with(|focused| {
            let Some((group, focused_no)) = focused else {
                return false;
            };
            if *focused_no != line_no {
                return false;
            }
            match (editing.as_deref(), group.as_deref()) {
                (None, None) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            }
        })
    }

    pub(crate) fn current_text(&self) -> String {
        let workspace = self.workspace.get();
        let groups = self.groups.get();
        let editing = self.editing.get();
        active_rules_buffer_text(&workspace, &groups, editing.as_deref())
    }

    pub(crate) fn current_text_untracked(&self) -> String {
        let workspace = self.workspace.get_untracked();
        let groups = self.groups.get_untracked();
        let editing = self.editing.get_untracked();
        active_rules_buffer_text(&workspace, &groups, editing.as_deref())
    }

    pub(crate) fn commit(&self, controls: &Controls, next: String) {
        let editing = self.editing.get_untracked();
        if let Some(group_name) = editing.as_deref() {
            let current_groups = self.groups.get_untracked();
            if let Some(updated) =
                update_rule_group_rules(&current_groups, group_name, next.clone())
            {
                if updated == current_groups {
                    return;
                }
                commit_groups(*self, controls, updated);
                return;
            }
            self.editing.set(None);
        }
        if self.workspace.with_untracked(|cur| cur == &next) {
            return;
        }
        self.workspace.set(next.clone());
        controls.hub.set_rules(&next);
        save_config_or_notify(controls, PrefName::Rules, |config| config.rules = next);
    }
}

/// Returns the rules text currently shown in the editor for `editing` (`None` = workspace).
pub(crate) fn active_rules_buffer_text(
    workspace: &str,
    groups: &[config::RuleGroup],
    editing: Option<&str>,
) -> String {
    if let Some(name) = editing
        && let Some(group) = groups
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(name))
    {
        return group.rules.clone();
    }
    workspace.to_string()
}

/// Combines workspace rules (highest precedence) with all enabled rule groups.
pub(crate) fn effective_rules_text(workspace: &str, groups: &[config::RuleGroup]) -> String {
    crate::rules::combine_effective_rules_text(groups, workspace)
}

pub(crate) fn has_enabled_group_rules(groups: &[config::RuleGroup]) -> bool {
    groups
        .iter()
        .any(|group| group.enabled && !group.rules.trim().is_empty())
}

pub(crate) fn toggle_rule_group_enabled(
    groups: &[config::RuleGroup],
    name: &str,
) -> Vec<config::RuleGroup> {
    groups
        .iter()
        .cloned()
        .map(|mut item| {
            if item.name.eq_ignore_ascii_case(name) {
                item.enabled = !item.enabled;
            }
            item
        })
        .collect()
}

pub(crate) fn remove_rule_group(
    groups: &[config::RuleGroup],
    name: &str,
) -> Vec<config::RuleGroup> {
    groups
        .iter()
        .filter(|item| !item.name.eq_ignore_ascii_case(name))
        .cloned()
        .collect()
}

pub(crate) fn rule_group_exists(groups: &[config::RuleGroup], name: Option<&str>) -> bool {
    let Some(group_name) = name else {
        return true;
    };
    groups
        .iter()
        .any(|item| item.name.eq_ignore_ascii_case(group_name))
}

pub(crate) fn rename_rule_group(
    groups: &[config::RuleGroup],
    old_name: &str,
    new_name: &str,
) -> Option<(Vec<config::RuleGroup>, String)> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let idx = groups
        .iter()
        .position(|item| item.name.eq_ignore_ascii_case(old_name))?;
    if groups
        .iter()
        .enumerate()
        .any(|(i, item)| i != idx && item.name.eq_ignore_ascii_case(trimmed))
    {
        return None;
    }
    let mut next = groups.to_vec();
    next[idx].name = trimmed.to_string();
    let clean = config::sanitize_rule_groups(next);
    let resolved = clean
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(trimmed))
        .map(|item| item.name.clone())
        .unwrap_or_else(|| trimmed.to_string());
    Some((clean, resolved))
}

pub(crate) fn update_rule_group_rules(
    groups: &[config::RuleGroup],
    name: &str,
    next_rules: String,
) -> Option<Vec<config::RuleGroup>> {
    let idx = groups
        .iter()
        .position(|item| item.name.eq_ignore_ascii_case(name))?;
    let mut updated = groups.to_vec();
    updated[idx].rules = next_rules;
    Some(updated)
}

fn commit_groups(target: RuleEditTarget, controls: &Controls, next: Vec<config::RuleGroup>) {
    let clean = config::sanitize_rule_groups(next);
    target.groups.set(clean.clone());
    controls.hub.set_rule_groups(&clean);
    save_config_or_notify(controls, PrefName::Rules, |config| {
        config.rule_groups = clean;
    });
}

fn confirm_new_group(
    target: RuleEditTarget,
    controls: &Controls,
    draft_name: Signal<String>,
    creating: Signal<bool>,
) {
    let name = draft_name.get_untracked().trim().to_string();
    draft_name.set(String::new());
    creating.set(false);
    if name.is_empty() {
        return;
    }
    let existing = target.groups.get_untracked();
    if let Some(found) = existing
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(&name))
    {
        target.editing.set(Some(found.name.clone()));
        set_status(controls, StatusMsg::RuleGroupExists(found.name.clone()));
        return;
    }
    if existing.len() >= config::RULE_GROUP_CAP {
        set_status(
            controls,
            StatusMsg::RuleGroupLimitReached(config::RULE_GROUP_CAP),
        );
        return;
    }
    let next = config::upsert_rule_group(&existing, &name, "", true);
    let Some(selected) = next
        .iter()
        .find(|item| item.name.eq_ignore_ascii_case(&name))
        .map(|item| item.name.clone())
    else {
        return;
    };
    commit_groups(target, controls, next);
    target.editing.set(Some(selected));
}

fn inline_group_name_row(
    a11y: impl IntoReactive<SharedString> + 'static,
    placeholder: impl IntoReactive<String> + 'static,
    draft_name: Signal<String>,
    on_submit: impl Fn() + Clone + 'static,
    on_cancel: impl Fn() + Clone + 'static,
    confirm_el: impl IntoElement,
    cancel_tip: (&'static str, &'static str),
    cancel_a11y: (&'static str, &'static str),
) -> View {
    let esc_cb = on_cancel.clone();
    let field = ui_text_input(draft_name, a11y, placeholder, move |t| {
        draft_name.set(t.to_string())
    })
    .h(move || scaled_px(ControlSize::Xs.height()))
    .px_1p5()
    .rounded(px(RADIUS_SM))
    .border_color(accent_blue_border())
    .text_size(move || scaled_px(TEXT_XS))
    .multiline(false)
    .auto_focus(true)
    .on_key_press(move |key: &str| {
        if key == "Escape" {
            esc_cb();
        }
    })
    .on_submit(move |_: &str| on_submit());
    let cancel_btn = ui_icon_button(ButtonVariant::Outline, ControlSize::Xs)
        .bg(bg_control())
        .accessibility_label(tr_opt(cancel_a11y.0, cancel_a11y.1))
        .on_press(on_cancel)
        .child(ui_muted_xs("×"));
    ui_row()
        .h(px(ControlSize::Xs.height()))
        .gap_1()
        .child(field)
        .child(confirm_el)
        .child(
            view()
                .flex_shrink_0()
                .tooltip(label_tip(cancel_tip.0, cancel_tip.1))
                .child(cancel_btn),
        )
}

fn new_group_trigger_btn(
    target: RuleEditTarget,
    draft_name: Signal<String>,
    creating: Signal<bool>,
    confirm_delete: Signal<Option<String>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let at_cap = move || target.groups.with(|g| g.len() >= config::RULE_GROUP_CAP);
    let tip = ui_tooltip(move || -> SharedString {
        if at_cap() {
            match ui_lang(langs) {
                Lang::Zh => format!(
                    "最多支持 {} 个规则分组，请先删除不需要的分组",
                    config::RULE_GROUP_CAP
                ),
                Lang::En => format!("Maximum {} rule groups reached", config::RULE_GROUP_CAP),
            }
            .into()
        } else {
            tr("新建可独立开关的规则分组", "Create a toggleable rule group")().into()
        }
    });
    view().flex_shrink_0().tooltip(tip).child(
        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
            .px_1p5()
            .gap_1()
            .hover(move |s| {
                s.bg(move || ui_pick(at_cap(), AdaptiveColor::TRANSPARENT, bg_control_hover()))
            })
            .disabled(at_cap)
            .accessibility_label(tr_opt("新建分组", "New group"))
            .on_press(move || {
                if !at_cap() {
                    confirm_delete.set(None);
                    draft_name.set(String::new());
                    creating.set(true);
                }
            })
            .child(
                ui_muted_xs(tr("+ 分组", "+ Group"))
                    .number_of_lines(1)
                    .font_weight(FontWeight::MEDIUM),
            ),
    )
}

pub(crate) fn rule_groups_bar(target: RuleEditTarget, controls: Arc<Controls>) -> impl IntoElement {
    let (langs, creating, draft_name, confirm_delete) = (
        ui_langs(),
        signal(false),
        signal(String::new()),
        signal(None::<String>),
    );
    let (group_c, add_c) = (controls.clone(), controls);
    ui_row()
        .w_full()
        .flex_wrap()
        .gap_1()
        .child(workspace_pill(target, confirm_delete))
        .child(each(
            move || target.groups.get(),
            |group| group.name.to_ascii_lowercase(),
            move |group, _| group_pill(target, group, group_c.clone(), confirm_delete),
        ))
        .child(
            when(
                move || creating.get(),
                move || new_group_inline(target, add_c.clone(), draft_name, creating),
            )
            .otherwise(move || {
                new_group_trigger_btn(target, draft_name, creating, confirm_delete, langs)
            }),
        )
}

fn workspace_pill(
    target: RuleEditTarget,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let is_selected = move || target.editing.get().is_none();
    let accent = move || is_selected() && !target.groups.with(Vec::is_empty);
    ui_button(ButtonVariant::Outline, ControlSize::Xs)
        .selected(is_selected)
        .px_2()
        .gap_1()
        .border_color(move || ui_pick(accent(), accent_blue_border(), border_subtle()))
        .bg(move || ui_pick(accent(), accent_blue_soft(), bg_control()))
        .hover(move |s| {
            s.bg(move || ui_pick(accent(), accent_blue_soft_hover(), bg_control_hover()))
        })
        .accessibility_label(tr_opt("当前规则", "Workspace"))
        .on_press(move || {
            confirm_delete.set(None);
            target.editing.set(None);
        })
        .child(
            ui_xs(move || -> SharedString {
                let count = target
                    .workspace
                    .with(|t| crate::rules::parse_rules(t).len());
                let base = tr("当前规则", "Workspace")();
                if count > 0 {
                    format!("{base} ({})", present::format_thousands(count as u64)).into()
                } else {
                    base.into()
                }
            })
            .number_of_lines(1)
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                ui_pick(
                    accent(),
                    accent_blue_text(),
                    ui_pick(is_selected(), fg_primary(), fg_secondary()),
                )
            }),
        )
}

fn group_pill_rename_input(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    controls: Arc<Controls>,
    renaming: Signal<bool>,
    draft_name: Signal<String>,
) -> impl IntoElement {
    let commit = Rc::new(move || {
        let old_name = group.with_untracked(|g| g.name.clone());
        let trimmed = draft_name.get_untracked().trim().to_string();
        renaming.set(false);
        if trimmed.is_empty() || trimmed == old_name {
            return;
        }
        let current = target.groups.get_untracked();
        let Some((next, resolved)) = rename_rule_group(&current, &old_name, &trimmed) else {
            if let Some(found) = current.iter().find(|i| {
                !i.name.eq_ignore_ascii_case(&old_name) && i.name.eq_ignore_ascii_case(&trimmed)
            }) {
                set_status(&controls, StatusMsg::RuleGroupExists(found.name.clone()));
            }
            return;
        };
        if target.editing.with_untracked(|s| {
            s.as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(&old_name))
        }) {
            target.editing.set(Some(resolved));
        }
        commit_groups(target, &controls, next);
    });
    let (enter_cb, btn_cb) = (commit.clone(), commit);
    let save_btn = view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "保存分组名称（Enter）",
            "Save group name (Enter)",
        ))
        .child(
            ui_icon_button(ButtonVariant::Outline, ControlSize::Xs)
                .border_color(accent_blue_border())
                .bg(accent_blue_soft())
                .hover(|s| s.bg(accent_blue_soft_hover()))
                .accessibility_label(tr_opt("保存名称", "Save group name"))
                .on_press(move || btn_cb())
                .child(glyph_px(
                    10.0,
                    || Glyph::Check,
                    || color(accent_blue_text()),
                )),
        );
    inline_group_name_row(
        tr("重命名分组", "Rename group"),
        tr("重命名…", "Rename…"),
        draft_name,
        move || enter_cb(),
        move || renaming.set(false),
        save_btn,
        ("取消重命名（Esc）", "Cancel rename (Esc)"),
        ("取消重命名", "Cancel rename"),
    )
    .w(px(148.0))
}

fn group_enable_checkbox(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    controls: Arc<Controls>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let is_enabled = move || group.with(|g| g.enabled);
    view()
        .flex_shrink_0()
        .tooltip(label_tip("启用 / 停用此分组", "Enable / disable group"))
        .child(ui_checkbox(
            is_enabled,
            move || -> Option<SharedString> {
                let name = group.with(|g| g.name.clone());
                Some(
                    match (ui_lang(langs), is_enabled()) {
                        (Lang::Zh, true) => format!("停用规则分组 {name}"),
                        (Lang::Zh, false) => format!("启用规则分组 {name}"),
                        (Lang::En, true) => format!("Disable rule group {name}"),
                        (Lang::En, false) => format!("Enable rule group {name}"),
                    }
                    .into(),
                )
            },
            move |_| {
                let name = group.with_untracked(|g| g.name.clone());
                let next = toggle_rule_group_enabled(&target.groups.get_untracked(), &name);
                commit_groups(target, &controls, next);
            },
        ))
}

fn group_select_btn(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    confirm_delete: Signal<Option<String>>,
    is_selected: impl Fn() -> bool + Copy + 'static,
    is_enabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
        .selected(is_selected)
        .min_w(px(0.0))
        .px_0()
        .accessibility_label(move || Some(group.with(|g| g.name.clone()).into()))
        .on_press(move || {
            confirm_delete.set(None);
            target
                .editing
                .set(Some(group.with_untracked(|g| g.name.clone())));
        })
        .child(
            ui_xs(move || -> SharedString {
                group
                    .with(|g| {
                        let n = crate::rules::parse_rules(&g.rules).len();
                        if n > 0 {
                            format!("{} ({})", g.name, present::format_thousands(n as u64))
                        } else {
                            g.name.clone()
                        }
                    })
                    .into()
            })
            .max_w(px(150.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                ui_pick(
                    is_selected(),
                    accent_blue_text(),
                    ui_pick(is_enabled(), fg_primary(), fg_muted()),
                )
            }),
        )
}

fn group_rename_btn(
    group: ReadSignal<config::RuleGroup>,
    renaming: Signal<bool>,
    rename_draft: Signal<String>,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .tooltip(label_tip("重命名此规则分组", "Rename rule group"))
        .child(
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .w(move || scaled_px(18.0))
                .h(move || scaled_px(18.0))
                .accessibility_label(tr_opt("重命名分组", "Rename group"))
                .on_press(move || {
                    confirm_delete.set(None);
                    rename_draft.set(group.with_untracked(|g| g.name.clone()));
                    renaming.set(true);
                })
                .child(glyph_px(10.0, || Glyph::RuleRewrite, || color(fg_muted()))),
        )
}

fn group_pill(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    controls: Arc<Controls>,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let (langs, renaming, rename_draft) = (ui_langs(), signal(false), signal(String::new()));
    let (toggle_c, rename_c, remove_c) = (controls.clone(), controls.clone(), controls);
    let is_selected = move || {
        let name = group.with(|g| g.name.clone());
        target.editing.with(|sel| {
            sel.as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(&name))
        })
    };
    let is_enabled = move || group.with(|g| g.enabled);
    when(
        move || renaming.get(),
        move || group_pill_rename_input(target, group, rename_c.clone(), renaming, rename_draft),
    )
    .otherwise(move || {
        ui_row()
            .h(px(ControlSize::Xs.height()))
            .pl_1p5()
            .pr_1()
            .max_w(px(240.0))
            .flex_shrink_0()
            .gap_1()
            .rounded(px(RADIUS_SM))
            .border_1()
            .border_color(move || ui_pick(is_selected(), accent_blue_border(), border_control()))
            .bg(move || ui_pick(is_selected(), accent_blue_soft(), bg_control()))
            .child(group_enable_checkbox(
                target,
                group,
                toggle_c.clone(),
                langs,
            ))
            .child(group_select_btn(
                target,
                group,
                confirm_delete,
                is_selected,
                is_enabled,
            ))
            .child(when(is_selected, move || {
                group_rename_btn(group, renaming, rename_draft, confirm_delete)
            }))
            .child(group_delete_button(
                target,
                group,
                remove_c.clone(),
                confirm_delete,
            ))
    })
}

fn delete_group_confirm_btn(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    controls: Arc<Controls>,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "再次点击确认删除此分组",
            "Click again to delete rule group",
        ))
        .child(
            ui_button(ButtonVariant::Danger, ControlSize::Xs)
                .h(move || scaled_px(20.0))
                .px_1()
                .accessibility_label(tr_opt(
                    "再次点击确认删除分组",
                    "Click again to delete rule group",
                ))
                .on_press(move || {
                    let name = group.with_untracked(|g| g.name.clone());
                    confirm_delete.set(None);
                    if target.editing.with_untracked(|s| {
                        s.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&name))
                    }) {
                        target.editing.set(None);
                    }
                    commit_groups(
                        target,
                        &controls,
                        remove_rule_group(&target.groups.get_untracked(), &name),
                    );
                    set_status(&controls, StatusMsg::RuleGroupDeleted(name));
                })
                .child(
                    compact_control_text(tr("确认？", "Del?"), TEXT_XS)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_on_accent()),
                ),
        )
}

fn group_delete_button(
    target: RuleEditTarget,
    group: ReadSignal<config::RuleGroup>,
    controls: Arc<Controls>,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let is_confirming = move || {
        group.with(|g| {
            confirm_delete.with(|p| {
                p.as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&g.name))
            })
        })
    };
    when(is_confirming, move || {
        delete_group_confirm_btn(target, group, controls.clone(), confirm_delete)
    })
    .otherwise(move || {
        view()
            .flex_shrink_0()
            .tooltip(label_tip(
                "删除此规则分组（点击两次确认）",
                "Delete rule group (click twice to confirm)",
            ))
            .child(
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .w(move || scaled_px(20.0))
                    .h(move || scaled_px(20.0))
                    .accessibility_label(tr_opt("删除分组", "Delete rule group"))
                    .on_press(move || {
                        confirm_delete.set(Some(group.with_untracked(|g| g.name.clone())))
                    })
                    .child(glyph_px(10.0, || Glyph::Close, || color(fg_muted()))),
            )
    })
}

fn new_group_inline(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft_name: Signal<String>,
    creating: Signal<bool>,
) -> impl IntoElement {
    let (enter_c, click_c) = (controls.clone(), controls);
    let add_btn = ui_button(ButtonVariant::Outline, ControlSize::Xs)
        .px_1p5()
        .border_color(accent_blue_border())
        .bg(accent_blue_soft())
        .hover(|s| s.bg(accent_blue_soft_hover()))
        .accessibility_label(tr_opt("创建", "Add"))
        .on_press(move || confirm_new_group(target, &click_c, draft_name, creating))
        .child(
            ui_xs(tr("创建", "Add"))
                .font_weight(FontWeight::MEDIUM)
                .text_color(accent_blue_text()),
        );
    inline_group_name_row(
        tr("新建分组名称", "New group name"),
        tr("分组名…", "Group…"),
        draft_name,
        move || confirm_new_group(target, &enter_c, draft_name, creating),
        move || {
            draft_name.set(String::new());
            creating.set(false);
        },
        add_btn,
        ("取消新建分组（Esc）", "Cancel new group (Esc)"),
        ("取消新建分组", "Cancel new group"),
    )
    .w(px(184.0))
}
