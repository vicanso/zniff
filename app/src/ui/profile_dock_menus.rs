//! Dropdown menus for saved presets and setup history inside `profile_dock`.

#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct ProfileDockMenuCtx {
    pub(crate) profiles: ProfileSignals,
    pub(crate) draft: QuickRuleDraftSignals,
    pub(crate) adopted: Signal<bool>,
    pub(crate) dropdown_open: Signal<bool>,
    pub(crate) history_open: Signal<bool>,
    pub(crate) controls: Arc<Controls>,
}

fn shown_profile_name(profiles: ProfileSignals) -> Option<String> {
    let typed = profiles.name.get();
    if !typed.trim().is_empty() {
        return Some(typed.trim().to_string());
    }
    let (f, b, r, u) = (
        profiles.filter.get(),
        profiles.bypass.get(),
        profiles.rules.get(),
        profiles.upstream.get(),
    );
    profiles
        .saved
        .with(|items| matched_saved_profile(items, &f, &b, &r, &u))
}

pub(super) fn record_current_profile_history(profiles: ProfileSignals) {
    record_profile_history(
        &profiles.name.get(),
        &profiles.filter.get(),
        &profiles.bypass.get(),
        &profiles.rules.get(),
        &profiles.upstream.get(),
        profiles.rules_on.get(),
        profiles.breaks_on.get(),
        profiles.show_tunnels.get(),
        profiles.history,
    );
}

fn switch_to_profile(
    profiles: ProfileSignals,
    draft: QuickRuleDraftSignals,
    controls: &Controls,
    preset: &config::SavedProfile,
    record_applied: bool,
) {
    record_current_profile_history(profiles);
    profiles.name.set(preset.name.clone());
    clear_quick_draft(draft);
    apply_saved_profile(
        preset,
        profiles.filter,
        profiles.bypass,
        profiles.rules,
        profiles.upstream,
        profiles.rules_on,
        profiles.breaks_on,
        profiles.show_tunnels,
        controls,
    );
    if record_applied {
        record_profile_history(
            &preset.name,
            &preset.filter,
            &preset.bypass_hosts,
            &preset.rules,
            &preset.upstream_proxy,
            preset.rules_enabled,
            preset.breaks_enabled,
            preset.show_tunnel_failures,
            profiles.history,
        );
    }
}

fn menu_count_badge(count: impl Fn() -> usize + 'static) -> impl IntoElement {
    ui_row()
        .h(px(16.0))
        .px_1()
        .rounded(px(RADIUS_SM))
        .flex_shrink_0()
        .bg(bg_card())
        .child(
            ui_mono_xs(move || count().to_string())
                .tabular_nums()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_muted()),
        )
}

fn dock_menu_row(active: impl Fn() -> bool + Copy + 'static) -> nsh_base::MenuItemElement {
    ui_menu_item_base()
        .w_full()
        .h(move || scaled_px(30.0))
        .px_2()
        .overflow_hidden()
        .border_1()
        .border_color(move || ui_pick(active(), accent_blue_border(), AdaptiveColor::TRANSPARENT))
        .bg(move || ui_pick(active(), accent_blue_soft(), AdaptiveColor::TRANSPARENT))
        .hover(move |s| {
            s.bg(move || ui_pick(active(), accent_blue_soft_hover(), bg_control_hover()))
        })
}

fn dock_trigger_tip(
    langs: Signal<Option<Lang>>,
    empty: impl Fn() -> bool + Copy + 'static,
    empty_msg: (&'static str, &'static str),
    ready_msg: (&'static str, &'static str),
) -> impl Fn() -> SharedString + 'static {
    move || {
        let (zh, en) = if empty() { empty_msg } else { ready_msg };
        t(ui_lang(langs), zh, en).into()
    }
}

fn dock_trigger_pill(
    active: impl Fn() -> bool + Copy + 'static,
    empty: impl Fn() -> bool + Copy + 'static,
    open: Signal<bool>,
    tip: impl IntoReactive<SharedString>,
    leading: impl IntoElement,
    label: impl IntoElement,
    count: impl Fn() -> usize + Copy + 'static,
) -> View {
    ui_control_trigger(active)
        .h(move || scaled_px(CONTROL_H))
        .disabled(empty)
        .disabled_style(|s| s.opacity(0.6))
        .hover(move |s| {
            s.bg(move || {
                ui_pick(
                    empty(),
                    bg_control(),
                    ui_pick(active(), accent_blue_soft_hover(), bg_control_hover()),
                )
            })
        })
        .active(move |s| s.bg(move || ui_pick(empty(), bg_control(), bg_control_active())))
        .tooltip(ui_tooltip_disabled(move || open.get(), tip))
        .child(leading)
        .child(label)
        .child(when(move || !empty(), move || menu_count_badge(count)))
}

fn saved_profile_key(item: &config::SavedProfile) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}",
        item.name, item.filter, item.bypass_hosts, item.rules, item.upstream_proxy
    )
}

fn history_entry_key(item: &config::SavedProfile) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        item.name,
        item.filter,
        item.bypass_hosts,
        item.rules,
        item.upstream_proxy,
        item.rules_enabled,
        item.breaks_enabled,
        item.show_tunnel_failures
    )
}

/// Saved setups dropdown menu inside the Preset popover dock.
pub(crate) fn profile_saved_menu(ctx: ProfileDockMenuCtx) -> impl IntoElement {
    let saved = ctx.profiles.saved;
    let dropdown_open = ctx.dropdown_open;
    let history_open = ctx.history_open;
    let confirm_delete = signal(None::<String>);
    let open = signal(false);
    effect(move || {
        let show = dropdown_open.get() && !saved.with(Vec::is_empty);
        untracked(|| open.set(show));
    });
    let trigger_ctx = ctx.clone();

    ui_menu_with(open, Placement::Bottom, Align::Start, move |next| {
        dropdown_open.set(next && !saved.with(Vec::is_empty));
        if next {
            history_open.set(false);
        } else {
            confirm_delete.set(None);
        }
    })
    .margin(px(8.0))
    .trigger(profile_saved_trigger(trigger_ctx))
    .child(profile_saved_popup(ctx, confirm_delete))
}

fn profile_saved_trigger(ctx: ProfileDockMenuCtx) -> impl IntoElement {
    let (profiles, saved, dropdown_open, langs) = (
        ctx.profiles,
        ctx.profiles.saved,
        ctx.dropdown_open,
        ui_langs(),
    );
    let has_name = move || shown_profile_name(profiles).is_some();
    let empty = move || saved.with(Vec::is_empty);

    dock_trigger_pill(
        move || dropdown_open.get() || has_name(),
        empty,
        dropdown_open,
        dock_trigger_tip(
            langs,
            empty,
            (
                "暂无已保存预设，可在下方填写名称后点保存",
                "No saved presets yet — enter a name below and click Save",
            ),
            ("选择或切换已保存预设", "Switch or clear saved preset"),
        ),
        ui_status_dot(move || ui_pick(has_name(), accent_blue(), fg_muted())).flex_shrink_0(),
        ui_sm_text(move || -> SharedString {
            let lang = ui_lang(langs);
            if let Some(name) = shown_profile_name(profiles) {
                name.into()
            } else if empty() {
                t(lang, "暂无已保存预设", "No saved presets").into()
            } else {
                t(lang, "选择已保存预设", "Saved presets").into()
            }
        })
        .flex_auto()
        .text_color(move || {
            ui_pick(
                has_name(),
                accent_blue_text(),
                ui_pick(empty(), fg_muted(), fg_secondary()),
            )
        }),
        move || saved.with(Vec::len),
    )
    .child(when(
        move || !empty(),
        move || glyph_px(12.0, || Glyph::Chevron, || color(fg_muted())),
    ))
    .min_w(px(132.0))
    .max_w(px(176.0))
}

fn profile_saved_popup(
    ctx: ProfileDockMenuCtx,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let profiles = ctx.profiles;
    let deselect_ctx = ctx.clone();
    ui_scroll_popup(
        360.0,
        Some(220.0),
        24.0,
        96.0,
        view()
            .w_full()
            .p_1()
            .gap_0p5()
            .child(when(
                move || shown_profile_name(profiles).is_some(),
                move || deselect_profile_section(deselect_ctx.clone(), confirm_delete),
            ))
            .child(each(profiles.saved, saved_profile_key, move |item, _| {
                saved_profile_menu_row(item, ctx.clone(), confirm_delete)
            })),
    )
}

fn deselect_profile_section(
    ctx: ProfileDockMenuCtx,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let (profiles, adopted, dropdown_open, ctrl) =
        (ctx.profiles, ctx.adopted, ctx.dropdown_open, ctx.controls);
    view()
        .w_full()
        .gap_1()
        .child(
            ui_menu_item_base()
                .w_full()
                .h(move || scaled_px(CONTROL_H))
                .px_2()
                .on_select(move || {
                    confirm_delete.set(None);
                    adopted.set(true);
                    deselect_active_profile(profiles, &ctrl);
                    dropdown_open.set(false);
                })
                .child(glyph_px(12.0, || Glyph::Close, || color(fg_muted())))
                .child(
                    control_text(tr("取消选择当前预设", "Deselect current preset"))
                        .flex_1()
                        .text_color(fg_secondary()),
                ),
        )
        .child(ui_divider().bg(border_subtle()).my_0p5())
}

fn saved_profile_delete_btn(
    item: ReadSignal<config::SavedProfile>,
    ctx: ProfileDockMenuCtx,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let (profiles, adopted, dropdown_open, ctrl) =
        (ctx.profiles, ctx.adopted, ctx.dropdown_open, ctx.controls);
    let is_confirming = move || {
        item.with(|p| {
            confirm_delete.with(|pend| {
                pend.as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&p.name))
            })
        })
    };
    when(is_confirming, move || {
        let rc = ctrl.clone();
        view()
            .flex_shrink_0()
            .tooltip(ui_tooltip(tr(
                "再次点击确认删除预设",
                "Click again to delete preset",
            )))
            .child(
                ui_button(ButtonVariant::Danger, ControlSize::Xs)
                    .px_2()
                    .accessibility_label(tr_opt(
                        "再次点击确认删除预设",
                        "Click again to delete preset",
                    ))
                    .on_press(move || {
                        let target = item.with(Clone::clone);
                        let name = target.name.clone();
                        confirm_delete.set(None);
                        adopted.set(true);
                        drop_saved_profile(
                            &target,
                            profiles.name,
                            profiles.saved,
                            profiles.history,
                            &rc,
                        );
                        set_status(&rc, StatusMsg::PresetDeleted(name));
                        if profiles.saved.with(Vec::is_empty) {
                            dropdown_open.set(false);
                        }
                    })
                    .child(
                        compact_control_text(tr("确认删除？", "Delete?"), TEXT_XS)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg_on_accent()),
                    ),
            )
    })
    .otherwise(move || {
        view()
            .flex_shrink_0()
            .tooltip(ui_tooltip(tr(
                "删除此预设（点击两次确认）",
                "Delete preset (click twice to confirm)",
            )))
            .child(
                ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .w(move || scaled_px(26.0))
                    .h(move || scaled_px(26.0))
                    .rounded(px(RADIUS_MD))
                    .accessibility_label(tr_opt("删除预设", "Delete preset"))
                    .on_press(move || {
                        confirm_delete.set(Some(item.with_untracked(|p| p.name.clone())))
                    })
                    .child(glyph_px(12.0, || Glyph::Trash, || color(fg_muted()))),
            )
    })
}

fn saved_profile_menu_row(
    item: ReadSignal<config::SavedProfile>,
    ctx: ProfileDockMenuCtx,
    confirm_delete: Signal<Option<String>>,
) -> impl IntoElement {
    let (profiles, draft, adopted, dropdown_open, preset_c) = (
        ctx.profiles,
        ctx.draft,
        ctx.adopted,
        ctx.dropdown_open,
        ctx.controls.clone(),
    );
    let is_active = move || is_saved_profile_active(profiles, item);
    ui_row()
        .h(px(30.0))
        .gap_1()
        .child(
            dock_menu_row(is_active)
                .flex_1()
                .min_w(px(0.0))
                .on_select(move || {
                    confirm_delete.set(None);
                    if is_active() {
                        adopted.set(true);
                        deselect_active_profile(profiles, &preset_c);
                    } else {
                        let preset = item.with(Clone::clone);
                        switch_to_profile(profiles, draft, &preset_c, &preset, true);
                        set_status(&preset_c, StatusMsg::PresetSwitched(preset.name));
                    }
                    dropdown_open.set(false);
                })
                .child(
                    ui_status_dot(move || ui_pick(is_active(), accent_blue(), fg_muted()))
                        .flex_shrink_0(),
                )
                .child(profile_name_chip(
                    move || item.with(|p| p.name.clone()),
                    124.0,
                ))
                .child(
                    control_text(move || item.with(profile_preview))
                        .flex_1()
                        .text_color(fg_secondary()),
                )
                .child(when(is_active, || {
                    ui_xs(tr("点击取消", "Click to clear"))
                        .flex_shrink_0()
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(accent_blue_text())
                })),
        )
        .child(saved_profile_delete_btn(item, ctx, confirm_delete))
}

fn is_saved_profile_active(
    profiles: ProfileSignals,
    item: ReadSignal<config::SavedProfile>,
) -> bool {
    let typed = profiles.name.get();
    if !typed.trim().is_empty() {
        return item.with(|p| p.name.eq_ignore_ascii_case(typed.trim()));
    }
    let (f, b, r, u) = (
        profiles.filter.get(),
        profiles.bypass.get(),
        profiles.rules.get(),
        profiles.upstream.get(),
    );
    if f.trim().is_empty() && b.trim().is_empty() && r.trim().is_empty() && u.trim().is_empty() {
        return false;
    }
    item.with(|p| {
        p.filter.trim() == f.trim()
            && p.bypass_hosts.trim() == b.trim()
            && p.rules.trim() == r.trim()
            && p.upstream_proxy.trim() == u.trim()
    })
}

fn profile_name_chip(name: impl Fn() -> String + 'static, max_w: f32) -> impl IntoElement {
    ui_row()
        .h(px(18.0))
        .max_w(px(max_w))
        .px_1p5()
        .rounded(px(RADIUS_SM))
        .flex_shrink_0()
        .overflow_hidden()
        .bg(accent_blue_soft())
        .child(
            ui_xs(name)
                .max_w(px(max_w - 12.0))
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(accent_blue_text()),
        )
}

/// Recent setup history dropdown menu inside the Preset popover dock.
pub(crate) fn profile_history_menu(ctx: ProfileDockMenuCtx) -> impl IntoElement {
    let history = ctx.profiles.history;
    let history_open = ctx.history_open;
    let dropdown_open = ctx.dropdown_open;
    let open = signal(false);
    effect(move || {
        let show = history_open.get() && !history.with(Vec::is_empty);
        untracked(|| open.set(show));
    });
    let trigger_ctx = ctx.clone();

    ui_menu_with(open, Placement::Bottom, Align::Start, move |next| {
        history_open.set(next && !history.with(Vec::is_empty));
        if next {
            dropdown_open.set(false);
        }
    })
    .margin(px(8.0))
    .trigger(profile_history_trigger(trigger_ctx))
    .child(profile_history_popup(ctx))
}

fn profile_history_trigger(ctx: ProfileDockMenuCtx) -> impl IntoElement {
    let (langs, history, history_open) = (ui_langs(), ctx.profiles.history, ctx.history_open);
    let empty = move || history.with(Vec::is_empty);
    let color_for = move || {
        ui_pick(
            history_open.get(),
            accent_blue_text(),
            ui_pick(empty(), fg_muted(), fg_secondary()),
        )
    };
    dock_trigger_pill(
        move || history_open.get(),
        empty,
        history_open,
        dock_trigger_tip(
            langs,
            empty,
            ("暂无历史版本", "No version history yet"),
            (
                "最近 10 个预设历史版本，点击可恢复",
                "Last 10 preset versions, click to restore",
            ),
        ),
        glyph_px(12.0, || Glyph::History, move || color(color_for())),
        text(tr("历史", "History"))
            .text_size(px(TEXT_SM))
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(color_for),
        move || history.with(Vec::len),
    )
    .px_2()
    .gap_1()
}

fn profile_history_popup(ctx: ProfileDockMenuCtx) -> impl IntoElement {
    let history = ctx.profiles.history;
    ui_scroll_popup(
        380.0,
        Some(240.0),
        24.0,
        96.0,
        view().w_full().p_1().gap_0p5().child(each(
            history,
            history_entry_key,
            move |item, index| history_profile_menu_row(item, index, ctx.clone()),
        )),
    )
}

fn history_profile_menu_row(
    item: ReadSignal<config::SavedProfile>,
    index: ReadSignal<usize>,
    ctx: ProfileDockMenuCtx,
) -> impl IntoElement {
    let (profiles, draft, ctrl) = (ctx.profiles, ctx.draft, ctx.controls);
    let is_current = move || {
        item.with(|p| {
            p.filter.trim() == profiles.filter.get().trim()
                && p.bypass_hosts.trim() == profiles.bypass.get().trim()
                && p.rules.trim() == profiles.rules.get().trim()
                && p.upstream_proxy.trim() == profiles.upstream.get().trim()
                && p.rules_enabled == profiles.rules_on.get()
                && p.breaks_enabled == profiles.breaks_on.get()
                && p.show_tunnel_failures == profiles.show_tunnels.get()
        })
    };
    dock_menu_row(is_current)
        .gap_1p5()
        .on_select(move || {
            let preset = item.with(Clone::clone);
            switch_to_profile(profiles, draft, &ctrl, &preset, false);
            set_status(&ctrl, StatusMsg::ProfileRestored(preset.name));
        })
        .child(
            ui_mono_xs(move || format!("#{}", index.get() + 1))
                .tabular_nums()
                .text_color(fg_muted()),
        )
        .child(profile_name_chip(
            move || item.with(|p| p.name.clone()),
            120.0,
        ))
        .child(
            control_text(move || item.with(profile_preview))
                .flex_1()
                .text_color(fg_secondary()),
        )
}
