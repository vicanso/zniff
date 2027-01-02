#[allow(unused_imports)]
use super::*;

const PATH_DISPLAY_CHOICES: &[(config::PathDisplay, &str, &str)] = &[
    (
        config::PathDisplay::Auto,
        "自动（无域名过滤时含域名）",
        "Auto (Host + Path when unfiltered)",
    ),
    (config::PathDisplay::PathOnly, "仅展示 Path", "Path only"),
    (
        config::PathDisplay::HostAndPath,
        "域名 + Path",
        "Host + Path",
    ),
    (config::PathDisplay::FullUrl, "完整 URL", "Full URL"),
];

const ELLIPSIZE_CHOICES: &[(config::ListEllipsize, &str, &str)] = &[
    (config::ListEllipsize::Head, "开头省略", "Ellipsize head"),
    (
        config::ListEllipsize::Middle,
        "中间省略",
        "Ellipsize middle",
    ),
    (config::ListEllipsize::Tail, "结尾省略", "Ellipsize tail"),
];

pub(crate) fn column_menu(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let open = signal(false);
    ui_menu(open, Placement::Bottom, Align::End)
        .offset(px(4.0))
        .trigger(column_picker_trigger(open))
        .child(column_picker_content(columns, controls, profiles, selected))
}

pub(crate) fn column_picker_trigger(open: Signal<bool>) -> impl IntoElement {
    ui_toolbar_trigger(move || open.get())
        .w(move || scaled_chrome_px(CONTROL_H))
        .h(move || scaled_chrome_px(CONTROL_H))
        .px_0()
        .gap_0()
        .label(tr("列", "Columns"))
        .tooltip(label_tip("列", "Columns"))
        .child(glyph(
            || Glyph::Columns,
            move || {
                color(if open.get() {
                    accent_blue_text()
                } else {
                    fg_secondary()
                })
            },
        ))
}

fn menu_surface_card() -> View {
    view()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .shadow_lg()
        .overflow_hidden()
}

pub(crate) fn column_picker_panel(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    menu_surface_card().child(column_picker_content(columns, controls, profiles, selected))
}

fn save_list_columns(columns: Signal<ListColumns>, controls: &Controls, next: ListColumns) {
    if next != columns.get() {
        columns.set(next);
        ui_save_pref(controls, PrefName::List, |config| next.write(config));
    }
}

fn column_toggle_item(
    checked: impl Fn() -> bool + Copy + 'static,
    locked: impl Fn() -> bool + Copy + 'static,
    a11y_label: impl Fn() -> Option<SharedString> + 'static,
    label: impl IntoReactive<SharedString>,
    on_toggle: impl Fn() + 'static,
) -> nsh_base::ToggleElement {
    toggle()
        .pressed(checked)
        .accessibility_label(a11y_label)
        .pl_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .flex_row()
        .items_center()
        .hover(move |s| {
            s.bg(move || {
                if locked() {
                    AdaptiveColor::TRANSPARENT
                } else {
                    bg_control_hover()
                }
            })
        })
        .active(move |s| {
            s.bg(move || {
                if locked() {
                    AdaptiveColor::TRANSPARENT
                } else {
                    bg_control_active()
                }
            })
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_change(move |_: &bool| on_toggle())
        .child(
            view()
                .w(px(10.0))
                .h(px(10.0))
                .flex_shrink_0()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(move || if checked() { accent_blue() } else { fg_muted() })
                .bg(move || if checked() { accent_blue() } else { bg_card() }),
        )
        .child(
            control_text(label)
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_color(move || {
                    if checked() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

fn column_picker_content(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let (fixed_c, scroll_c, reset_c, path_c, ellip_c) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
    );
    view()
        .w(px(268.0))
        .max_w(move || px((window().width.0 - 16.0).max(160.0)))
        .max_h(move || px((window().height.0 - 24.0).max(180.0)))
        .overflow_hidden()
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 26.0).max(178.0)))
                .child(
                    view()
                        .w_full()
                        .p_1()
                        .gap_0p5()
                        .child(ui_menu_group_label("固定列", "Fixed columns"))
                        .children(
                            (0..3).map(move |slot| column_slot_row(columns, fixed_c.clone(), slot)),
                        )
                        .child(ui_menu_divider())
                        .child(ui_menu_group_label("可滚动列", "Scrollable columns"))
                        .children(
                            (3..ListColumn::ORDERED.len())
                                .map(move |slot| column_slot_row(columns, scroll_c.clone(), slot)),
                        )
                        .child(when(
                            move || columns.get().has_custom_order(),
                            move || column_reset_order(columns, reset_c.clone()),
                        ))
                        .child(ui_menu_divider())
                        .child(ui_menu_group_label("路径展示", "Path display"))
                        .children(PATH_DISPLAY_CHOICES.iter().map(move |&(m, zh, en)| {
                            column_path_display_choice(columns, path_c.clone(), m, zh, en)
                        }))
                        .child(ui_menu_divider())
                        .child(ui_menu_group_label("文本省略", "Truncation"))
                        .children(ELLIPSIZE_CHOICES.iter().map(move |&(m, zh, en)| {
                            column_ellipsize_choice(columns, ellip_c.clone(), m, zh, en)
                        }))
                        .child(ui_menu_divider())
                        .child(ui_menu_group_label("流量展示", "Traffic visibility"))
                        .child(column_non_http_row(
                            profiles.show_non_http,
                            profiles.hidden_non_http,
                            selected,
                            controls,
                        )),
                ),
        )
}

fn column_non_http_row(
    show_non_http: Signal<bool>,
    hidden_non_http: Signal<usize>,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let row_label = move || -> SharedString {
        let (on, hidden) = (show_non_http.get(), hidden_non_http.get());
        match ui_lang(langs) {
            Lang::Zh if on => "显示非 HTTP（TCP/TLS） (开启)".into(),
            Lang::Zh if hidden > 0 => format!("显示非 HTTP（TCP/TLS） (已隐藏 {hidden})").into(),
            Lang::Zh => "显示非 HTTP（TCP/TLS） (关闭)".into(),
            Lang::En if on => "Show non-HTTP (TCP/TLS) (on)".into(),
            Lang::En if hidden > 0 => format!("Show non-HTTP (TCP/TLS) ({hidden} hidden)").into(),
            Lang::En => "Show non-HTTP (TCP/TLS) (off)".into(),
        }
    };
    column_toggle_item(
        move || show_non_http.get(),
        || false,
        move || Some(row_label()),
        tr("显示非 HTTP（TCP/TLS）", "Show non-HTTP (TCP/TLS)"),
        move || {
            set_show_non_http(
                show_non_http,
                selected,
                &controls,
                !show_non_http.get_untracked(),
            )
        },
    )
    .w_full()
    .h(px(30.0))
    .pr_2()
    .child(when(
        move || !show_non_http.get() && hidden_non_http.get() > 0,
        move || {
            ui_badge(
                move || SharedString::from(hidden_non_http.get().to_string()),
                BadgeTone::Accent,
            )
            .px_1()
        },
    ))
}

pub(crate) fn column_slot_row(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    slot: usize,
) -> impl IntoElement {
    let (toggle_c, up_c, down_c) = (controls.clone(), controls.clone(), controls);
    let is_on = move || {
        let cols = columns.get();
        cols.on(cols.order[slot])
    };
    let locked = move || is_on() && columns.get().visible_count() <= 1;
    let langs = ui_langs();
    let row_label = move || -> SharedString {
        let cols = columns.get();
        let (zh, en) = cols.order[slot].labels();
        let (label, state) = match (
            ui_lang(langs),
            !cols.on(cols.order[slot]),
            cols.visible_count() <= 1,
        ) {
            (Lang::Zh, true, _) => (zh, "隐藏"),
            (Lang::Zh, false, true) => (zh, "锁定"),
            (Lang::Zh, false, false) => (zh, "显示"),
            (Lang::En, true, _) => (en, "hidden"),
            (Lang::En, false, true) => (en, "locked"),
            (Lang::En, false, false) => (en, "visible"),
        };
        format!("{label} ({state})").into()
    };
    view()
        .h(px(30.0))
        .pr_0p5()
        .gap_0p5()
        .flex_row()
        .items_center()
        .child(
            column_toggle_item(
                is_on,
                locked,
                move || Some(row_label()),
                move || {
                    let (zh, en) = columns.get().order[slot].labels();
                    tr(zh, en)()
                },
                move || {
                    let cur = columns.get();
                    save_list_columns(columns, &toggle_c, cur.toggle(cur.order[slot]));
                },
            )
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .pr_1p5()
            .opacity(move || if locked() { 0.55_f32 } else { 1.0_f32 })
            .disabled(locked),
        )
        .child(column_move_button(columns, up_c, slot, -1))
        .child(column_move_button(columns, down_c, slot, 1))
}

pub(crate) fn column_move_button(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    slot: usize,
    delta: isize,
) -> impl IntoElement {
    let can_move = ListColumns::can_move_slot(slot, delta);
    let icon = if delta < 0 {
        Glyph::ChevronUp
    } else {
        Glyph::Chevron
    };
    let (zh, en) = if delta < 0 {
        ("上移", "Move up")
    } else {
        ("下移", "Move down")
    };
    let btn = ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
        .disabled(!can_move)
        .accessibility_label(tr_opt(zh, en))
        .child(glyph_px(
            12.0,
            move || icon,
            move || color(if can_move { fg_secondary() } else { fg_muted() }),
        ));
    if can_move {
        view()
            .flex_shrink_0()
            .tooltip(label_tip(zh, en))
            .child(btn.on_press(move || {
                let cur = columns.get();
                save_list_columns(columns, &controls, cur.move_by(cur.order[slot], delta));
            }))
    } else {
        view().flex_shrink_0().child(btn.opacity(0.28))
    }
}

pub(crate) fn column_reset_order(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ui_row_button(
        || false,
        move || {
            save_list_columns(columns, &controls, columns.get().reset_order());
        },
    )
    .h(px(CONTROL_H))
    .justify_start()
    .border_color(AdaptiveColor::TRANSPARENT)
    .child(view().w(px(10.0)).h(px(10.0)).flex_shrink_0())
    .child(
        control_text(tr("恢复默认列序", "Reset column order"))
            .text_size(px(TEXT_SM))
            .text_color(accent_blue_text()),
    )
}

pub(crate) fn column_path_display_choice(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    path_display: config::PathDisplay,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    marked_radio_stay(
        move || columns.get().path_display == path_display,
        tr(zh, en),
        move || {
            save_list_columns(
                columns,
                &controls,
                columns.get().with_path_display(path_display),
            )
        },
    )
}

pub(crate) fn column_ellipsize_choice(
    columns: Signal<ListColumns>,
    controls: Arc<Controls>,
    ellipsize: config::ListEllipsize,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    marked_radio_stay(
        move || columns.get().ellipsize == ellipsize,
        tr(zh, en),
        move || save_list_columns(columns, &controls, columns.get().with_ellipsize(ellipsize)),
    )
}

pub(crate) fn edit_action_label(
    lang: Lang,
    target_id: Option<u64>,
    paused: Option<(u64, BreakSide)>,
) -> &'static str {
    match (target_id, paused) {
        (Some(id), Some((pid, BreakSide::Response))) if id == pid => {
            t(lang, "编辑响应", "Edit response")
        }
        (Some(id), Some((pid, BreakSide::Request))) if id == pid => {
            t(lang, "编辑请求", "Edit request")
        }
        _ => t(lang, "编辑重发", "Edit & resend"),
    }
}

#[derive(Clone)]
struct RowMenuCtx {
    picked: Signal<Option<u64>>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    controls: Arc<Controls>,
    filter: Signal<String>,
    shown: Shown,
    baseline: Signal<Option<u64>>,
    profiles: ProfileSignals,
    menu_open: Signal<bool>,
    langs: Signal<Option<Lang>>,
}

impl RowMenuCtx {
    fn lang(&self) -> Lang {
        ui_lang(self.langs)
    }

    fn can_local(&self) -> bool {
        self.picked.get().is_some_and(|id| {
            with_active_session(&self.controls, |s| {
                s.get(id).is_some_and(|f| {
                    !f.is_marker()
                        && f.protocol != session::Protocol::Tunnel
                        && f.relay_source().is_none()
                })
            })
        })
    }

    fn can_mutate(&self) -> bool {
        !is_active_tab_read_only(&self.controls)
    }

    fn can_live(&self) -> bool {
        self.can_mutate() && self.can_local()
    }

    fn select_picked(&self, target: u64, publish: bool) {
        if self.selected.get_untracked() != Some(target) {
            reset_compose(self.compose);
            self.selected.set(Some(target));
            if publish {
                publish_detail_for_controls(
                    &self.shown,
                    &self.controls,
                    Some(target),
                    self.lang(),
                    self.baseline.get_untracked(),
                );
            }
        }
    }

    fn close_run(&self, run: impl Fn(&Self) + 'static) -> impl Fn() + 'static {
        let c = self.clone();
        move || {
            c.menu_open.set(false);
            run(&c);
        }
    }

    fn item(
        &self,
        zh: &'static str,
        en: &'static str,
        run: impl Fn(&Self) + 'static,
    ) -> impl IntoElement {
        action_item(tr(zh, en), self.close_run(run))
    }

    fn item_if(
        &self,
        zh: &'static str,
        en: &'static str,
        ok: impl Fn(&Self) -> bool + Clone + 'static,
        run: impl Fn(&Self) + 'static,
    ) -> impl IntoElement {
        let chk = self.clone();
        action_item_enabled(tr(zh, en), move || ok(&chk), self.close_run(run))
    }

    fn dyn_if(
        &self,
        label: impl Fn(&Self) -> SharedString + 'static,
        ok: impl Fn(&Self) -> bool + Clone + 'static,
        run: impl Fn(&Self) + 'static,
    ) -> impl IntoElement {
        let (lbl_c, chk_c) = (self.clone(), self.clone());
        action_item_enabled(
            move || label(&lbl_c),
            move || ok(&chk_c),
            self.close_run(run),
        )
    }

    fn tog_if(
        &self,
        marked: fn(&Self) -> bool,
        ok: fn(&Self) -> bool,
        on_pair: (&'static str, &'static str),
        off_pair: (&'static str, &'static str),
        run: impl Fn(&Self) + 'static,
    ) -> impl IntoElement {
        let (mk_c, chk_c, lbl_c) = (self.clone(), self.clone(), self.clone());
        marked_action_enabled(
            move || marked(&mk_c),
            move || ok(&chk_c),
            move || {
                let (zh, en) = if marked(&lbl_c) { on_pair } else { off_pair };
                SharedString::from(t(lbl_c.lang(), zh, en))
            },
            self.close_run(run),
        )
    }
}

fn marker_context_items(ctx: RowMenuCtx) -> impl IntoElement {
    view()
        .w_full()
        .p_1()
        .gap_0p5()
        .child(ctx.item("只看此标记段", "Filter this section", |c| {
            if let Some(id) = c.picked.get()
                && let Some(label) =
                    with_active_session(&c.controls, |s| s.get(id).map(|f| f.path.clone()))
            {
                c.filter.set(marker_filter_token(&label));
            }
        }))
        .child(ctx.item("复制标记名称", "Copy marker label", |c| {
            if let Some(id) = c.picked.get()
                && let Some(label) =
                    with_active_session(&c.controls, |s| s.get(id).map(|f| f.path.clone()))
            {
                set_clipboard(label);
                set_status(&c.controls, StatusMsg::CopiedMarker);
            }
        }))
        .child(ui_menu_divider())
        .child(ctx.item_if(
            "删除标记",
            "Delete marker",
            RowMenuCtx::can_mutate,
            |c| {
                if guard_read_only_tab(&c.controls) {
                    return;
                }
                if let Some(id) = c.picked.get() {
                    c.controls.hub.remove_marker(id);
                    if c.selected.get() == Some(id) {
                        c.selected.set(None);
                    }
                }
            },
        ))
}

fn flow_color_swatch(ctx: &RowMenuCtx, color: session::FlowColor) -> impl IntoElement {
    let (chk_c, ring_c, bg_c, lbl_c, act_c) = (
        ctx.clone(),
        ctx.clone(),
        ctx.clone(),
        ctx.clone(),
        ctx.clone(),
    );
    button()
        .w(px(24.0))
        .h(px(24.0))
        .p_0()
        .rounded_full()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(move || {
            ui_pick(
                flow_color(&ring_c.controls, ring_c.picked.get()) == Some(color),
                flow_color_dot(color),
                border_control(),
            )
        })
        .bg(move || {
            ui_pick(
                flow_color(&bg_c.controls, bg_c.picked.get()) == Some(color),
                bg_control_active(),
                AdaptiveColor::TRANSPARENT,
            )
        })
        .hover(|s| s.bg(bg_control_hover()))
        .disabled(move || !chk_c.can_mutate())
        .focus_visible(apply_focus_ring)
        .accessibility_label(move || {
            let lang = lbl_c.lang();
            SharedString::from(format!(
                "{} {}",
                t(lang, "标记颜色", "Highlight"),
                color.label_full(lang)
            ))
        })
        .on_press(move || {
            act_c.menu_open.set(false);
            let picked = act_c.picked.get();
            let next = if flow_color(&act_c.controls, picked) == Some(color) {
                None
            } else {
                Some(color)
            };
            set_flow_color(&act_c.controls, picked, next);
        })
        .child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .rounded_full()
                .bg(flow_color_dot(color)),
        )
}

fn flow_color_picker_row(ctx: &RowMenuCtx) -> impl IntoElement {
    let (top_c, clear_chk_c, clear_act_c) = (ctx.clone(), ctx.clone(), ctx.clone());
    let swatches = session::FlowColor::ALL
        .into_iter()
        .fold(ui_row().w_full().justify_between().gap_1(), |row, color| {
            row.child(flow_color_swatch(ctx, color))
        });
    view()
        .w_full()
        .px_2()
        .py_1()
        .gap_1()
        .child(
            ui_row()
                .w_full()
                .justify_between()
                .gap_1()
                .child(
                    text(move || {
                        let lang = top_c.lang();
                        let title = t(lang, "标记颜色", "Highlight");
                        match flow_color(&top_c.controls, top_c.picked.get()) {
                            Some(c) => SharedString::from(format!("{title} · {}", c.label(lang))),
                            None => SharedString::from(title),
                        }
                    })
                    .text_size(move || scaled_px(TEXT_XS))
                    .text_color(fg_muted()),
                )
                .child(when(
                    move || flow_color(&clear_chk_c.controls, clear_chk_c.picked.get()).is_some(),
                    move || {
                        let act_c = clear_act_c.clone();
                        let chk_c = clear_act_c.clone();
                        button()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(RADIUS_SM))
                            .hover(|s| s.bg(bg_control_hover()))
                            .disabled(move || !chk_c.can_mutate())
                            .focus_visible(apply_focus_ring)
                            .on_press(move || {
                                act_c.menu_open.set(false);
                                set_flow_color(&act_c.controls, act_c.picked.get(), None);
                            })
                            .child(
                                text(tr("清除", "Clear"))
                                    .text_size(move || scaled_px(TEXT_XS))
                                    .text_color(accent_blue_text()),
                            )
                    },
                )),
        )
        .child(swatches)
}

fn flow_state_replay_items(ctx: &RowMenuCtx) -> impl IntoElement {
    view()
        .w_full()
        .gap_0p5()
        .child(ctx.tog_if(
            |c| flow_pinned(&c.controls, c.picked.get()),
            RowMenuCtx::can_mutate,
            ("取消星标", "Unstar"),
            ("星标", "Star"),
            |c| toggle_pin(&c.controls, c.picked.get()),
        ))
        .child(flow_color_picker_row(ctx))
        .child(ctx.tog_if(
            |c| {
                c.baseline
                    .get()
                    .is_some_and(|id| c.picked.get() == Some(id))
            },
            |_| true,
            ("取消基准", "Clear baseline"),
            ("基准", "Baseline"),
            |c| set_baseline(&c.controls, c.picked.get(), c.baseline, &c.shown, c.lang()),
        ))
        .child(ctx.item_if("备注…", "Note…", RowMenuCtx::can_mutate, |c| {
            if let Some(target) = c.picked.get() {
                c.select_picked(target, true);
            }
            c.shown.repeating.set(false);
            c.shown.editing_comment.set(true);
        }))
        .child(ui_menu_divider())
        .child(ctx.item_if("重放", "Replay", RowMenuCtx::can_live, |c| {
            replay_flow(&c.controls, c.picked.get(), ReplayOverride::default());
        }))
        .child(
            ctx.item_if("批量重放…", "Repeat…", RowMenuCtx::can_live, |c| {
                if refuse_relay(&c.controls, c.picked.get()) {
                    return;
                }
                if let Some(target) = c.picked.get() {
                    c.select_picked(target, false);
                }
                c.shown.editing_comment.set(false);
                c.shown.repeating.set(true);
            }),
        )
}

fn flow_rule_edit_items(ctx: &RowMenuCtx) -> impl IntoElement {
    let (qr_chk, qr_act) = (ctx.clone(), ctx.clone());
    view()
        .w_full()
        .gap_0p5()
        .child(ctx.dyn_if(
            |c| SharedString::from(edit_action_label(c.lang(), c.picked.get(), c.paused.get())),
            RowMenuCtx::can_live,
            |c| {
                let target = c.picked.get();
                if target.is_some() {
                    c.selected.set(target);
                }
                begin_compose(&c.controls, target, c.compose);
            },
        ))
        .child(
            ctx.item_if("填入断点", "Add break", RowMenuCtx::can_local, |c| {
                fill_break_rule(&c.controls, c.picked.get(), c.profiles.rules);
            }),
        )
        .child(ctx.dyn_if(
            |c| {
                #[cfg(not(target_arch = "wasm32"))]
                let saves_file = c.picked.get().is_some_and(|id| {
                    with_active_session(&c.controls, |s| {
                        s.get(id).is_some_and(|f| !f.response_body.is_empty())
                    })
                });
                #[cfg(target_arch = "wasm32")]
                let saves_file = {
                    let _ = c;
                    false
                };
                t(
                    c.lang(),
                    if saves_file {
                        "本地映射…"
                    } else {
                        "本地映射"
                    },
                    if saves_file {
                        "Map local…"
                    } else {
                        "Map local"
                    },
                )
                .into()
            },
            RowMenuCtx::can_local,
            |c| map_local_from_flow(c.controls.clone(), c.picked.get(), c.profiles.rules),
        ))
        .child(flow_quick_rule_section(
            move || qr_chk.can_local(),
            move |action| {
                qr_act.menu_open.set(false);
                let target = qr_act.picked.get();
                if action == FlowQuickRuleAction::MockResponse {
                    if let Some(flow_id) = target {
                        qr_act.select_picked(flow_id, true);
                    }
                    begin_inline_mock(&qr_act.controls, target, qr_act.compose);
                } else {
                    open_quick_rule_for_flow(&qr_act.controls, qr_act.profiles, target, action);
                }
            },
        ))
}

fn flow_context_items(ctx: RowMenuCtx) -> impl IntoElement {
    view()
        .w_full()
        .p_1()
        .gap_0p5()
        .child(ctx.item("复制 URL", "Copy URL", |c| {
            copy_part(&c.controls, c.picked.get(), CopyPart::Url)
        }))
        .child(ctx.item("复制 cURL", "Copy cURL", |c| {
            copy_part(&c.controls, c.picked.get(), CopyPart::Curl)
        }))
        .child(ctx.item("复制给 AI", "Copy for AI", |c| {
            copy_snippet(&c.controls, c.picked.get(), Snippet::AiContext)
        }))
        .child(ui_menu_divider())
        .child(ctx.item("只看", "Focus", |c| {
            focus_host(&c.controls, c.picked.get(), c.filter)
        }))
        .child(ctx.item("屏蔽", "Mute", |c| {
            mute_host(&c.controls, c.picked.get(), c.filter)
        }))
        .child(ui_menu_divider())
        .child(flow_state_replay_items(&ctx))
        .child(flow_rule_edit_items(&ctx))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn row_context_menu(
    picked: Signal<Option<u64>>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    controls: Arc<Controls>,
    filter: Signal<String>,
    shown: Shown,
    baseline: Signal<Option<u64>>,
    profiles: ProfileSignals,
    menu_open: Signal<bool>,
) -> impl IntoElement {
    let ctx = RowMenuCtx {
        picked,
        selected,
        paused,
        compose,
        controls,
        filter,
        shown,
        baseline,
        profiles,
        menu_open,
        langs: ui_langs(),
    };
    let (marker_c, flow_c) = (ctx.clone(), ctx.clone());
    let is_marker = move || {
        marker_c.picked.get().is_some_and(|id| {
            with_active_session(&marker_c.controls, |s| {
                s.get(id).is_some_and(session::Flow::is_marker)
            })
        })
    };
    menu_surface_card()
        .w(px(196.0))
        .max_w(move || px((window().width.0 - 16.0).max(160.0)))
        .max_h(move || px((window().height.0 - 24.0).max(160.0)))
        .child(
            scroll()
                .w_full()
                .max_h(move || px((window().height.0 - 26.0).max(158.0)))
                .child(
                    when(is_marker, move || marker_context_items(ctx.clone()))
                        .otherwise(move || flow_context_items(flow_c.clone())),
                ),
        )
}

pub(crate) fn quick_kind(kind: u8) -> crate::rules::QuickRule {
    use crate::rules::QuickRule;
    [
        QuickRule::Replace,
        QuickRule::Remote,
        QuickRule::Local,
        QuickRule::Delay,
        QuickRule::Break,
        QuickRule::BreakRes,
        QuickRule::Header,
        QuickRule::Query,
        QuickRule::Cors,
        QuickRule::Throttle,
        QuickRule::Cert,
        QuickRule::Json,
        QuickRule::NoCache,
        QuickRule::Block,
        QuickRule::Resolve,
        QuickRule::Hook,
        QuickRule::Upstream,
        QuickRule::WsReplace,
        QuickRule::ReplayHar,
    ][(kind % 19) as usize]
}

fn save_rules_and_notify(
    controls: &Controls,
    rules_text: Signal<String>,
    next: String,
    ok_msg: StatusMsg,
) {
    rules_text.set(next.clone());
    controls.hub.set_rules(&next);
    if ui_save_pref(controls, PrefName::Rules, |config| config.rules = next) {
        set_status(controls, ok_msg);
    }
}

pub(crate) fn fill_break_rule(controls: &Controls, id: Option<u64>, rules_text: Signal<String>) {
    if refuse_relay(controls, id) {
        return;
    }
    let Some(flow) = selected_flow(controls, id) else {
        return;
    };
    let Some(next) = crate::rules::append_break_line(&rules_text.get(), &flow.host, &flow.path)
    else {
        return;
    };
    save_rules_and_notify(
        controls,
        rules_text,
        next,
        StatusMsg::BreakRuleAdded(format!("{}{}", flow.host, flow.path)),
    );
}

pub(crate) fn map_local_from_flow(
    controls: Arc<Controls>,
    id: Option<u64>,
    rules_text: Signal<String>,
) {
    if refuse_relay(&controls, id) {
        return;
    }
    let Some(flow) = selected_flow(&controls, id) else {
        return;
    };
    let (host, path, status) = (flow.host.clone(), flow.path.clone(), flow.status);
    #[cfg(not(target_arch = "wasm32"))]
    if !flow.response_body.is_empty() {
        let ext = present::content_type(&flow.response_headers)
            .and_then(present::image_extension)
            .unwrap_or_else(|| body_extension(&flow.response_headers, &flow.response_body));
        let dialog = save_dialog_with_default_dir()
            .file_name(format!("{}.{}", flow.id, ext))
            .filter(nsh_core::file_dialog::FileFilter::new(
                ext.to_ascii_uppercase(),
                [ext],
            ));
        let body = flow.response_body;
        spawn_detached(async move {
            match pick_save_path_after_paint(dialog).await {
                DialogOutcome::Picked(save_path) => {
                    if let Err(err) = write_export_file(&save_path, &body) {
                        set_status(&controls, StatusMsg::SaveFailed(err.to_string()));
                        return;
                    }
                    let file_text = save_path.display().to_string();
                    if let Some(next) = crate::rules::append_map_local_line(
                        &rules_text.get(),
                        &host,
                        &path,
                        Some(&file_text),
                        status,
                    ) {
                        set_clipboard(file_text.clone());
                        save_rules_and_notify(
                            &controls,
                            rules_text,
                            next,
                            StatusMsg::MappedLocal(file_text),
                        );
                    }
                }
                DialogOutcome::Cancelled => set_status(&controls, StatusMsg::SaveCancelled),
                DialogOutcome::Busy => {}
                DialogOutcome::Failed(err) => set_status(&controls, StatusMsg::SaveFailed(err)),
            }
        });
        return;
    }
    if let Some(next) = crate::rules::append_map_local_line(
        &rules_text.get(),
        &host,
        &path,
        None,
        Some(status.unwrap_or(200)),
    ) {
        save_rules_and_notify(
            &controls,
            rules_text,
            next,
            StatusMsg::MappedLocal(format!("{host}{path}")),
        );
    }
}

pub(crate) fn flow_pinned(controls: &Controls, id: Option<u64>) -> bool {
    id.is_some_and(|id| {
        with_active_session(controls, |session| {
            session.get(id).is_some_and(|flow| flow.pinned)
        })
    })
}

pub(crate) fn flow_color(controls: &Controls, id: Option<u64>) -> Option<session::FlowColor> {
    id.and_then(|id| {
        with_active_session(controls, |session| {
            session.get(id).and_then(session::Flow::flow_color)
        })
    })
}
