//! Footer Watch Alerts badge and popover panel (E6).

#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct WatchPopoverProps {
    pub(crate) open: Signal<bool>,
    pub(crate) rules: Signal<Vec<config::WatchRule>>,
    pub(crate) eval: Signal<crate::watch::WatchEvaluation>,
    pub(crate) effective_filter: Signal<String>,
    pub(crate) list_filter: Signal<String>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) active_tab: Signal<u64>,
    pub(crate) baseline: Signal<Option<u64>>,
    pub(crate) primary_filter: Signal<String>,
    pub(crate) filter_enabled: Signal<bool>,
    pub(crate) controls: Arc<Controls>,
}

#[derive(Clone)]
struct WatchNavCtx {
    rules: Signal<Vec<config::WatchRule>>,
    eval: Signal<crate::watch::WatchEvaluation>,
    list_filter: Signal<String>,
    selected: Signal<Option<u64>>,
    active_tab: Signal<u64>,
    baseline: Signal<Option<u64>>,
    primary_filter: Signal<String>,
    filter_enabled: Signal<bool>,
    open: Signal<bool>,
    edit: WatchEditState,
    controls: Arc<Controls>,
}

fn persist_watch_rules(
    controls: &Controls,
    rules: Signal<Vec<config::WatchRule>>,
    next: Vec<config::WatchRule>,
) {
    let cleaned = config::sanitize_watch_rules(next);
    rules.set(cleaned.clone());
    if let Err(err) = save_config(|cfg| cfg.watch_rules = cleaned) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::List,
                err: err.to_string(),
            },
        );
    }
}

fn add_watch_rule(
    controls: &Controls,
    rules: Signal<Vec<config::WatchRule>>,
    mut rule: config::WatchRule,
    replace_actions: bool,
) -> bool {
    let filter = rule.filter.trim().to_string();
    if filter.is_empty() {
        return false;
    }
    rule.filter = filter.clone();
    rule.name = rule.name.trim().to_string();
    let mut next = rules.get_untracked();
    if let Some(existing) = next
        .iter_mut()
        .find(|r| r.filter.eq_ignore_ascii_case(&filter))
    {
        if !rule.name.is_empty() {
            existing.name = rule.name;
        }
        existing.enabled = true;
        if replace_actions {
            existing.auto_pin = rule.auto_pin;
            existing.auto_color = rule.auto_color;
            existing.auto_comment = rule.auto_comment;
            existing.webhook_url = rule.webhook_url;
        }
    } else {
        rule.enabled = true;
        next.insert(0, rule);
    }
    persist_watch_rules(controls, rules, next);
    true
}

pub(crate) fn watch_popover(props: WatchPopoverProps) -> impl IntoElement {
    let (open, eval) = (props.open, props.eval);
    let edit = WatchEditState::new(open);
    ui_popover_with(open, Placement::Top, Align::End, move |next| {
        if !next {
            close_watch_action_editor(edit);
        }
    })
    .trigger(watch_trigger(open, eval))
    .child(watch_panel(props, edit))
}

fn watch_trigger_label(lang: Lang, hits: usize, active: usize) -> SharedString {
    let base = t(lang, "提醒", "Watch");
    if hits > 0 {
        format!("{base} · {}", present::format_thousands(hits as u64)).into()
    } else if active > 0 {
        format!("{base} ({})", present::format_thousands(active as u64)).into()
    } else {
        base.into()
    }
}

fn watch_trigger(
    open: Signal<bool>,
    eval: Signal<crate::watch::WatchEvaluation>,
) -> impl IntoElement {
    let langs = ui_langs();
    let has_hits = move || eval.with(|e| e.total_hits > 0);
    let has_active = move || eval.with(|e| e.active_rules > 0);
    let tone_color = move |rest: AdaptiveColor| {
        if has_hits() {
            status_warn_fg()
        } else if open.get() || has_active() {
            accent_blue_text()
        } else {
            rest
        }
    };

    footer_warn_trigger_pill(has_hits, move || open.get() || has_active())
        .label(tr("匹配提醒", "Watch Alerts"))
        .child(glyph_px(
            ControlSize::Xs.icon_size(),
            || Glyph::Alert,
            move || color(tone_color(fg_muted())),
        ))
        .child(
            text(move || {
                let (hits, active) = eval.with(|e| (e.total_hits, e.active_rules));
                watch_trigger_label(ui_lang(langs), hits, active)
            })
            .tabular_nums()
            .text_size(px(TEXT_XS))
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || tone_color(fg_secondary())),
        )
}

fn watch_panel(props: WatchPopoverProps, edit: WatchEditState) -> impl IntoElement {
    let (draft_filter, draft_name) = (signal(String::new()), signal(String::new()));
    let draft_actions_open = signal(false);
    let draft_actions = WatchActionDraftSignals::new();
    let (rules, effective_filter, controls_save_cur) =
        (props.rules, props.effective_filter, props.controls.clone());
    let ctx = WatchNavCtx {
        rules,
        eval: props.eval,
        list_filter: props.list_filter,
        selected: props.selected,
        active_tab: props.active_tab,
        baseline: props.baseline,
        primary_filter: props.primary_filter,
        filter_enabled: props.filter_enabled,
        open: props.open,
        edit,
        controls: props.controls.clone(),
    };

    view()
        .w(move || px((window().width.0 - 24.0).clamp(320.0, 420.0)))
        .p_3()
        .gap_2p5()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(ui_section_header(tr("匹配提醒", "Watch Alerts")))
                .child(when(
                    move || !effective_filter.get().trim().is_empty(),
                    move || {
                        let c = controls_save_cur.clone();
                        ui_pill_button(
                            tr("监听当前过滤", "Watch current filter"),
                            || true,
                            move || {
                                let rule = config::WatchRule {
                                    filter: effective_filter.get_untracked(),
                                    ..Default::default()
                                };
                                add_watch_rule(&c, rules, rule, false);
                            },
                        )
                    },
                )),
        )
        .child(watch_add_form(
            draft_name,
            draft_filter,
            draft_actions_open,
            draft_actions,
            rules,
            props.controls,
        ))
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 220.0).clamp(180.0, 340.0)))
                .child(watch_rules_list(ctx)),
        )
}

fn watch_add_form(
    draft_name: Signal<String>,
    draft_filter: Signal<String>,
    actions_open: Signal<bool>,
    draft_actions: WatchActionDraftSignals,
    rules: Signal<Vec<config::WatchRule>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let filter_focus = element_ref();
    let (controls_add, controls_enter, controls_action_enter) =
        (controls.clone(), controls.clone(), controls);
    let invalid_draft = computed(move || {
        let f = draft_filter.get();
        f.trim().is_empty()
            || !validate_filter_syntax(&f).is_empty()
            || !draft_actions.webhook_valid()
    });
    let submit = move |c: &Controls| {
        let expr = draft_filter.get_untracked();
        if expr.trim().is_empty()
            || !validate_filter_syntax(&expr).is_empty()
            || !draft_actions.webhook_valid()
        {
            return;
        }
        let mut rule = config::WatchRule {
            name: draft_name.get_untracked(),
            filter: expr,
            enabled: true,
            ..Default::default()
        };
        draft_actions.apply_to(&mut rule);
        if add_watch_rule(c, rules, rule, true) {
            draft_name.set(String::new());
            draft_filter.set(String::new());
            draft_actions.reset();
            actions_open.set(false);
        }
    };
    let on_action_submit: Rc<dyn Fn()> = Rc::new(move || submit(&controls_action_enter));
    view()
        .gap_1p5()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(view().flex_1().min_w(px(0.0)).child(filter_assist_input(
                    draft_filter,
                    tr(
                        "过滤表达式（如 status:5xx host:api.vicanso.dev）",
                        "Filter expr (e.g. status:5xx host:api.vicanso.dev)",
                    ),
                    ControlSize::Sm.height(),
                    10.0,
                    filter_focus,
                )))
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .disabled(move || invalid_draft.get())
                        .accessibility_label(tr_opt("添加提醒规则", "Add watch rule"))
                        .on_press(move || submit(&controls_add))
                        .child(
                            control_text(tr("添加", "Add"))
                                .text_size(move || scaled_chrome_px(TEXT_SM))
                                .text_color(fg_on_accent()),
                        ),
                ),
        )
        .child(filter_syntax_error_inline(draft_filter))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1p5()
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        ui_text_input(
                            move || draft_name.get(),
                            tr("可选备注名", "Optional label"),
                            tr(
                                "可选备注名（如：支付接口 5xx）",
                                "Optional label (e.g. Checkout 5xx)",
                            ),
                            move |v| draft_name.set(v.to_string()),
                        )
                        .px_2()
                        .bg(bg_canvas())
                        .text_color(fg_secondary())
                        .on_submit(move |_: &str| submit(&controls_enter)),
                    ),
                )
                .child(
                    ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                        .h(move || scaled_chrome_px(26.0))
                        .px_2()
                        .accessibility_label(tr_opt("配置自动动作", "Configure auto actions"))
                        .on_press(move || actions_open.set(!actions_open.get_untracked()))
                        .child(
                            control_text(tr("动作", "Actions"))
                                .text_size(move || scaled_chrome_px(TEXT_XS)),
                        ),
                ),
        )
        .child(when(
            move || actions_open.get(),
            move || watch_action_fields_panel(draft_actions, Rc::clone(&on_action_submit)),
        ))
}

fn watch_rules_list(ctx: WatchNavCtx) -> impl IntoElement {
    when(
        move || ctx.rules.with(Vec::is_empty),
        move || {
            view().py_4().px_2().items_center().justify_center().child(
                text(tr(
                    "保存过滤条件后，新流量命中时将自动弹窗提醒并在此计数",
                    "Save a filter expression to count hits and alert when new matching flows arrive",
                ))
                .text_center()
                .text_size(px(TEXT_SM))
                .text_color(fg_muted()),
            )
        },
    )
    .otherwise(move || {
        let ctx = ctx.clone();
        view().w_full().gap_1p5().child(each(
            move || ctx.rules.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(idx, rule)| format!("{idx}:{}", rule.filter),
            move |item, _| watch_rule_row(item, ctx.clone()),
        ))
    })
}

fn jump_to_watch_rule(ctx: &WatchNavCtx, filter: String, latest_id: Option<u64>) {
    let switched_live = ctx.active_tab.get_untracked() != LIVE_TAB_ID;
    if switched_live {
        switch_tab(&ctx.controls, LIVE_TAB_ID);
        ctx.active_tab.set(LIVE_TAB_ID);
        ctx.baseline.set(baseline_id_for_active_tab(&ctx.controls));
    }
    let primary = ctx.primary_filter.get_untracked();
    if ctx.filter_enabled.get_untracked() && !primary.trim().is_empty() {
        let combined = merge_secondary_filter(&primary, &filter);
        let blocked = ctx.controls.hub.with_session(|s| {
            !s.matching_with_previous_start(&filter).is_empty()
                && s.matching_with_previous_start(&combined).is_empty()
        });
        if blocked {
            ctx.filter_enabled.set(false);
            set_status(&ctx.controls, StatusMsg::PrimaryFilterPausedForWatch);
        }
    }
    ctx.list_filter.set(filter);
    if let Some(id) = latest_id {
        ctx.selected.set(Some(id));
    } else if switched_live {
        ctx.selected.set(None);
    }
    close_watch_action_editor(ctx.edit);
    ctx.open.set(false);
}

fn watch_row_jump_button(
    item: ReadSignal<(usize, config::WatchRule)>,
    jump_ctx: WatchNavCtx,
    enabled: impl Fn() -> bool + Copy + 'static,
    filter_str: impl Fn() -> String + Copy + 'static,
    hit_info: impl Fn() -> (usize, Option<u64>) + Copy + 'static,
) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .tooltip(label_tip(
            "点击切到实时会话并过滤此提醒",
            "Filter live flows by this watch rule",
        ))
        .child(
            ui_row_button(
                || false,
                move || {
                    let f = item.with_untracked(|(_, r)| r.filter.clone());
                    jump_to_watch_rule(&jump_ctx, f, hit_info().1);
                },
            )
            .px_1()
            .py_0p5()
            .gap(px(1.0))
            .rounded(px(RADIUS_SM))
            .border_color(AdaptiveColor::TRANSPARENT)
            .flex_col()
            .items_start()
            .justify_center()
            .accessibility_label(move || Some(filter_str().into()))
            .child(
                text(move || -> SharedString {
                    item.with(|(_, r)| {
                        if r.name.is_empty() {
                            r.filter.clone()
                        } else {
                            r.name.clone()
                        }
                    })
                    .into()
                })
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Tail)
                .text_size(px(TEXT_SM))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || if enabled() { fg_primary() } else { fg_muted() }),
            )
            .child(when(
                move || item.with(|(_, r)| !r.name.is_empty()),
                move || {
                    mono(move || -> SharedString { filter_str().into() })
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Tail)
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted())
                },
            ))
            .child(watch_rule_action_badges(item)),
        )
}

fn watch_rule_row_header(
    item: ReadSignal<(usize, config::WatchRule)>,
    ctx: WatchNavCtx,
    edit_lbl_filter: String,
    hit_info: impl Fn() -> (usize, Option<u64>) + Copy + 'static,
) -> impl IntoElement {
    let (toggle_ctx, jump_ctx, edit_ctx, delete_ctx) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx);
    let enabled = move || item.with(|(_, r)| r.enabled);
    let filter_str = move || item.with(|(_, r)| r.filter.clone());
    let edit_langs = ui_langs();

    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(ui_checkbox(
            enabled,
            tr_opt("启用或停用此提醒", "Toggle watch rule"),
            move |next_checked| {
                let target_filter = item.with_untracked(|(_, r)| r.filter.clone());
                let mut next = toggle_ctx.rules.get_untracked();
                if let Some(r) = next
                    .iter_mut()
                    .find(|r| r.filter.eq_ignore_ascii_case(&target_filter))
                {
                    r.enabled = next_checked;
                }
                persist_watch_rules(&toggle_ctx.controls, toggle_ctx.rules, next);
            },
        ))
        .child(watch_row_jump_button(
            item, jump_ctx, enabled, filter_str, hit_info,
        ))
        .child(ui_tone_badge(
            move || SharedString::from(present::format_thousands(hit_info().0 as u64)),
            move || {
                if hit_info().0 > 0 {
                    BadgeTone::Warn
                } else {
                    BadgeTone::Neutral
                }
            },
        ))
        .child(
            view()
                .tooltip(ui_tooltip(tr("编辑自动动作", "Edit auto actions")))
                .child(
                    ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .accessibility_label(move || {
                            let lang = ui_lang(edit_langs);
                            Some(SharedString::from(format!(
                                "{}: {}",
                                t(lang, "编辑自动动作", "Edit auto actions"),
                                edit_lbl_filter
                            )))
                        })
                        .on_press(move || {
                            let snapshot = item.with_untracked(|(_, r)| r.clone());
                            toggle_watch_action_editor(edit_ctx.edit, &snapshot);
                        })
                        .child(glyph_px(12.0, || Glyph::Sliders, || color(fg_muted()))),
                ),
        )
        .child(
            ui_timed_confirm_danger_button(ControlSize::Xs, "×", tr("删?", "Del?"), move || {
                let target_filter = item.with_untracked(|(_, r)| r.filter.clone());
                if delete_ctx
                    .edit
                    .editing_filter
                    .get_untracked()
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case(&target_filter))
                {
                    close_watch_action_editor(delete_ctx.edit);
                }
                let mut next = delete_ctx.rules.get_untracked();
                next.retain(|r| !r.filter.eq_ignore_ascii_case(&target_filter));
                persist_watch_rules(&delete_ctx.controls, delete_ctx.rules, next);
            })
            .min_w(px(ControlSize::Xs.height()))
            .px_1p5(),
        )
}

fn watch_rule_row(
    item: ReadSignal<(usize, config::WatchRule)>,
    ctx: WatchNavCtx,
) -> impl IntoElement {
    let rule_filter = item.with_untracked(|(_, r)| r.filter.clone());
    let edit_state = ctx.edit;
    let eval_ctx = ctx.eval;
    let hit_info = move || {
        let f = item.with(|(_, r)| r.filter.clone());
        eval_ctx.with(|e| {
            e.rules
                .iter()
                .find(|s| s.filter.eq_ignore_ascii_case(&f))
                .map(|s| (s.hit_count, s.recent_ids.first().copied()))
                .unwrap_or((0, None))
        })
    };
    let save_filter = rule_filter.clone();
    let save_ctx = ctx.clone();
    let on_save_actions: Rc<dyn Fn()> = Rc::new(move || {
        if !save_ctx.edit.draft.webhook_valid() {
            return;
        }
        let mut next = save_ctx.rules.get_untracked();
        if let Some(target) = next
            .iter_mut()
            .find(|r| r.filter.eq_ignore_ascii_case(&save_filter))
        {
            save_ctx.edit.draft.apply_to(target);
        }
        persist_watch_rules(&save_ctx.controls, save_ctx.rules, next);
        close_watch_action_editor(save_ctx.edit);
    });

    view()
        .w_full()
        .px_2()
        .py_1p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_canvas())
        .flex_col()
        .gap_1()
        .child(watch_rule_row_header(
            item,
            ctx,
            rule_filter.clone(),
            hit_info,
        ))
        .child(watch_rule_inline_editor(
            rule_filter,
            edit_state,
            on_save_actions,
        ))
}
