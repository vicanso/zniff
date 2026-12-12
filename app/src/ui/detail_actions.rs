#[allow(unused_imports)]
use super::*;

const SNIPPET_ENTRIES: [(&str, &str, Snippet); 11] = [
    ("fetch", "fetch", Snippet::Fetch),
    ("Python", "Python", Snippet::Python),
    ("Rust (reqwest)", "Rust (reqwest)", Snippet::RustReqwest),
    ("Go (net/http)", "Go (net/http)", Snippet::GoHttp),
    ("HTTPie", "HTTPie", Snippet::Httpie),
    ("PowerShell", "PowerShell", Snippet::PowerShell),
    ("JS (axios)", "JS (axios)", Snippet::Axios),
    ("Kotlin (OkHttp)", "Kotlin (OkHttp)", Snippet::KotlinOkHttp),
    (
        "Swift (URLSession)",
        "Swift (URLSession)",
        Snippet::SwiftUrlSession,
    ),
    ("TS 类型", "TS types", Snippet::Types),
    ("Rust 结构体", "Rust struct", Snippet::RustStruct),
];

fn can_mutate_flow(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl Fn() -> bool + Clone {
    move || {
        let _ = selected.get();
        shown.relay.get().is_empty() && !is_active_tab_read_only(&controls)
    }
}

pub(crate) fn summary_primary_actions(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let langs = ui_langs();
    let can_pin = can_mutate_flow(shown, controls.clone(), selected);
    let can_replay = can_mutate_flow(shown, controls.clone(), selected);
    let (pin_c, rep_c) = (controls.clone(), controls);
    let pin_col = move |on, off| if shown.pinned.get() { on } else { off };
    let pin_btn = ui_toggle_button(ControlSize::Sm, move || shown.pinned.get())
        .accessibility_label(move || {
            let l = ui_lang(langs);
            Some(
                if shown.pinned.get() {
                    t(l, "取消星标", "Unstar")
                } else {
                    t(l, "星标", "Star")
                }
                .into(),
            )
        })
        .disabled(move || !can_pin())
        .border_color(move || pin_col(accent_blue_border(), border_control()))
        .bg(move || pin_col(accent_blue_soft(), bg_control()))
        .on_press(move || toggle_pin(&pin_c, selected.get()))
        .child(glyph(
            move || {
                if shown.pinned.get() {
                    Glyph::StarFilled
                } else {
                    Glyph::Star
                }
            },
            move || color(pin_col(accent_blue_text(), fg_secondary())),
        ))
        .child(
            control_text(move || -> SharedString {
                let l = ui_lang(langs);
                if shown.pinned.get() {
                    t(l, "已星标", "Starred")
                } else {
                    t(l, "星标", "Star")
                }
                .into()
            })
            .text_color(move || pin_col(accent_blue_text(), fg_secondary())),
        );
    let rep_btn = ui_button(ButtonVariant::Outline, ControlSize::Sm)
        .accessibility_label(tr_opt("重放", "Replay"))
        .disabled(move || !can_replay())
        .on_press(move || replay_flow(&rep_c, selected.get(), ReplayOverride::default()))
        .child(glyph(|| Glyph::Replay, || color(fg_secondary())))
        .child(control_text(tr("重放", "Replay")).text_color(fg_secondary()));
    ui_row()
        .gap_1p5()
        .child(
            view()
                .tooltip(label_tip(
                    "星标此流量（清空未星标时保留）",
                    "Star flow (kept when clearing unstarred)",
                ))
                .child(pin_btn),
        )
        .child(
            view()
                .tooltip(label_tip(
                    "重放请求（Cmd/Ctrl+R）",
                    "Replay request (Cmd/Ctrl+R)",
                ))
                .child(rep_btn),
        )
}

fn code_snippets_section(
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    code_open: Signal<bool>,
) -> impl IntoElement {
    let mut group = view().w_full().pt_0p5().pl_2().gap_0p5();
    for (zh, en, snippet) in SNIPPET_ENTRIES {
        let cb = controls.clone();
        group = group.child(action_item(tr(zh, en), move || {
            copy_snippet(&cb, selected.get(), snippet)
        }));
    }
    collapsible()
        .w_full()
        .open(move || code_open.get())
        .reveal(true)
        .content(group)
        .child(
            ui_menu_item_base()
                .h(move || scaled_px(30.0))
                .gap_1p5()
                .justify_between()
                .close_on_select(false)
                .on_select(move || code_open.update(|v| *v = !*v))
                .child(
                    control_text(tr("复制为代码（11）", "Copy as code (11)"))
                        .text_color(fg_secondary()),
                )
                .child(ui_rotating_chevron(
                    11.0,
                    move || code_open.get(),
                    || color(fg_muted()),
                )),
        )
}

fn copy_part_item(
    zh: &'static str,
    en: &'static str,
    part: CopyPart,
    controls: &Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let c = controls.clone();
    action_item(tr(zh, en), move || copy_part(&c, selected.get(), part))
}

fn detail_copy_menu_group(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    code_open: Signal<bool>,
) -> View {
    let (c_ai, save, save_check) = (controls.clone(), controls.clone(), controls.clone());
    let has_res_body = move || {
        !shown.response_body.get().is_empty()
            || !shown.response_hex.with(Vec::is_empty)
            || !shown.preview.get().is_empty()
            || selected
                .get()
                .and_then(|id| selected_flow(&save_check, Some(id)))
                .is_some_and(|flow| !flow.response_body.is_empty())
    };
    view()
        .w_full()
        .gap_0p5()
        .child(copy_part_item(
            "复制 URL",
            "Copy URL",
            CopyPart::Url,
            &controls,
            selected,
        ))
        .child(copy_part_item(
            "复制 cURL",
            "Copy cURL",
            CopyPart::Curl,
            &controls,
            selected,
        ))
        .child(action_item(tr("复制给 AI", "Copy for AI"), move || {
            copy_snippet(&c_ai, selected.get(), Snippet::AiContext);
        }))
        .child(code_snippets_section(controls.clone(), selected, code_open))
        .child(copy_part_item(
            "复制请求",
            "Copy request",
            CopyPart::Request,
            &controls,
            selected,
        ))
        .child(copy_part_item(
            "复制响应",
            "Copy response",
            CopyPart::Response,
            &controls,
            selected,
        ))
        .child(action_item_enabled(
            tr("另存响应…", "Save response…"),
            has_res_body,
            move || {
                #[cfg(not(target_arch = "wasm32"))]
                export_response(save.clone(), selected.get());
                #[cfg(target_arch = "wasm32")]
                export_response_web(save.clone(), selected.get());
            },
        ))
}

fn detail_mark_menu_group(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    filter: Signal<String>,
    baseline: Signal<Option<u64>>,
) -> View {
    let (c_focus, c_mute, c_pin, c_base, c_pretty) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls,
    );
    let langs = ui_langs();
    let is_base = move || baseline.get().is_some_and(|id| selected.get() == Some(id));
    let toggle_lbl = move |on, zh_on, en_on, zh_off, en_off| -> SharedString {
        let l = ui_lang(langs);
        if on {
            t(l, zh_on, en_on)
        } else {
            t(l, zh_off, en_off)
        }
        .into()
    };
    view()
        .w_full()
        .gap_0p5()
        .child(menu_rule())
        .child(action_item(tr("只看", "Focus"), move || {
            focus_host(&c_focus, selected.get(), filter)
        }))
        .child(action_item(tr("屏蔽", "Mute"), move || {
            mute_host(&c_mute, selected.get(), filter)
        }))
        .child(menu_rule())
        .child(marked_action(
            move || shown.pinned.get(),
            move || toggle_lbl(shown.pinned.get(), "取消星标", "Unstar", "星标", "Star"),
            move || toggle_pin(&c_pin, selected.get()),
        ))
        .child(marked_action(
            is_base,
            move || toggle_lbl(is_base(), "取消基准", "Clear baseline", "基准", "Baseline"),
            move || set_baseline(&c_base, selected.get(), baseline, &shown, ui_lang(langs)),
        ))
        .child(action_item(tr("备注…", "Note…"), move || {
            shown.repeating.set(false);
            shown.editing_comment.set(true);
        }))
        .child(marked_action(
            move || shown.pretty.get(),
            tr("美化", "Pretty"),
            move || {
                shown.req_doc_preview.set(false);
                shown.res_doc_preview.set(false);
                shown.req_json_tree.set(false);
                shown.res_json_tree.set(false);
                shown.pretty.set(!shown.pretty.get());
                reset_body_offsets(shown);
                publish_detail_for_controls(
                    &shown,
                    &c_pretty,
                    selected.get(),
                    ui_lang(langs),
                    baseline.get(),
                );
            },
        ))
}

fn break_send_menu_item(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
) -> impl IntoElement {
    let langs = ui_langs();
    let is_req_break = move || {
        !compose.response.get()
            && paused
                .get()
                .is_some_and(|(id, side)| selected.get() == Some(id) && side == BreakSide::Request)
    };
    when(
        move || compose.composing.get() && !compose.response.get(),
        move || {
            let c = controls.clone();
            action_item_enabled(
                move || -> SharedString {
                    let l = ui_lang(langs);
                    if is_req_break() {
                        t(l, "放行", "Continue")
                    } else {
                        t(l, "发送", "Send")
                    }
                    .into()
                },
                move || shown.relay.get().is_empty(),
                move || {
                    if is_req_break()
                        || c.hub.paused().is_some_and(|(id, side)| {
                            selected.get() == Some(id) && side == BreakSide::Request
                        })
                    {
                        continue_break(&c, compose, selected, paused);
                        return;
                    }
                    replay_flow(
                        &c,
                        selected.get(),
                        ReplayOverride {
                            method: Some(compose.method.get()),
                            url: Some(compose.url.get()),
                            headers: Some(parse_header_text(&compose.headers.get())),
                            body: Some(compose.body.get().into_bytes()),
                        },
                    );
                },
            )
        },
    )
}

fn detail_flow_menu_group(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    profiles: ProfileSignals,
) -> View {
    let rules_text = profiles.rules;
    let can_local = move || shown.relay.get().is_empty();
    let can_mutate = can_mutate_flow(shown, controls.clone(), selected);
    let (c_rep, c_rpt, c_edt, c_brk, c_map, c_qr, c_send) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls,
    );
    let langs = ui_langs();
    let map_label = move || -> SharedString {
        #[cfg(not(target_arch = "wasm32"))]
        let saves_file =
            !shown.response_body.get().is_empty() || !shown.response_hex.with(Vec::is_empty);
        #[cfg(target_arch = "wasm32")]
        let saves_file = false;
        if saves_file {
            t(ui_lang(langs), "本地映射…", "Map local…")
        } else {
            t(ui_lang(langs), "本地映射", "Map local")
        }
        .into()
    };
    view()
        .w_full()
        .gap_0p5()
        .child(menu_rule())
        .child(action_item_enabled(
            tr("重放", "Replay"),
            can_mutate.clone(),
            move || {
                replay_flow(&c_rep, selected.get(), ReplayOverride::default());
            },
        ))
        .child(action_item_enabled(
            tr("批量重放…", "Repeat…"),
            can_mutate.clone(),
            move || {
                if !refuse_relay(&c_rpt, selected.get()) {
                    shown.editing_comment.set(false);
                    shown.repeating.set(true);
                }
            },
        ))
        .child(action_item_enabled(
            move || -> SharedString {
                edit_action_label(ui_lang(langs), selected.get(), paused.get()).into()
            },
            can_mutate,
            move || begin_compose(&c_edt, selected.get(), compose),
        ))
        .child(action_item_enabled(
            tr("填入断点", "Add break"),
            can_local,
            move || {
                fill_break_rule(&c_brk, selected.get(), rules_text);
            },
        ))
        .child(action_item_enabled(map_label, can_local, move || {
            map_local_from_flow(c_map.clone(), selected.get(), rules_text);
        }))
        .child(flow_quick_rule_section_opts(false, can_local, move |act| {
            open_quick_rule_for_flow(&c_qr, profiles, selected.get(), act);
        }))
        .child(break_send_menu_item(
            shown, c_send, selected, paused, compose,
        ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn detail_actions(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    filter: Signal<String>,
    profiles: ProfileSignals,
    baseline: Signal<Option<u64>>,
) -> impl IntoElement {
    let open = signal(false);
    let code_open = signal(false);
    let items = view()
        .w_full()
        .p_1()
        .gap_0p5()
        .child(detail_copy_menu_group(
            shown,
            controls.clone(),
            selected,
            code_open,
        ))
        .child(detail_mark_menu_group(
            shown,
            controls.clone(),
            selected,
            filter,
            baseline,
        ))
        .child(detail_flow_menu_group(
            shown, controls, selected, paused, compose, profiles,
        ));
    ui_menu(open, Placement::Bottom, Align::End)
        .trigger(detail_more_trigger(open))
        .child(ui_menu_scroll_body(208.0, items))
}

pub(crate) fn detail_more_trigger(open: Signal<bool>) -> impl IntoElement {
    let fg = move || {
        if open.get() {
            accent_blue_text()
        } else {
            fg_secondary()
        }
    };
    ui_control_trigger(move || open.get())
        .h(move || scaled_px(CONTROL_H))
        .px_2()
        .gap_1()
        .flex_shrink_0()
        .child(control_text(tr("更多", "More")).text_color(fg))
        .child(glyph(|| Glyph::Chevron, move || color(fg())))
}

fn detail_menu_item(
    enabled: impl Fn() -> bool + 'static + Clone,
    close_on_select: bool,
    on_select: impl Fn() + 'static,
) -> nsh_base::MenuItemElement {
    let (e_dis, e_hov, e_act) = (enabled.clone(), enabled.clone(), enabled);
    ui_menu_item_base()
        .h(move || scaled_px(30.0))
        .disabled(move || !e_dis())
        .disabled_style(|s| s.opacity(0.45))
        .close_on_select(close_on_select)
        .on_select(on_select)
        .hover(move |s| {
            let e = e_hov.clone();
            s.bg(move || {
                if e() {
                    bg_control_hover()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
        })
        .active(move |s| {
            let e = e_act.clone();
            s.bg(move || {
                if e() {
                    bg_control_active()
                } else {
                    AdaptiveColor::TRANSPARENT
                }
            })
        })
}

pub(crate) fn action_item(
    label: impl IntoReactive<SharedString>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    action_item_enabled(label, || true, on_select)
}

pub(crate) fn action_item_enabled(
    label: impl IntoReactive<SharedString>,
    enabled: impl Fn() -> bool + 'static + Clone,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let fg_check = enabled.clone();
    detail_menu_item(enabled, true, on_select).child(control_text(label).text_color(move || {
        if fg_check() {
            fg_secondary()
        } else {
            fg_muted()
        }
    }))
}

pub(crate) fn marked_action(
    marked: impl Fn() -> bool + 'static + Clone,
    label: impl IntoReactive<SharedString>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    marked_action_inner_opts(marked, || true, label, true, on_select)
}

pub(crate) fn marked_action_enabled(
    marked: impl Fn() -> bool + 'static + Clone,
    enabled: impl Fn() -> bool + 'static + Clone,
    label: impl IntoReactive<SharedString>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    marked_action_inner_opts(marked, enabled, label, true, on_select)
}

pub(crate) fn marked_radio_stay(
    marked: impl Fn() -> bool + 'static + Clone,
    label: impl IntoReactive<SharedString>,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    marked_action_inner_opts(marked, || true, label, false, on_select)
}

pub(crate) fn marked_action_inner_opts(
    marked: impl Fn() -> bool + 'static + Clone,
    enabled: impl Fn() -> bool + 'static + Clone,
    label: impl IntoReactive<SharedString>,
    close_on_select: bool,
    on_select: impl Fn() + 'static,
) -> impl IntoElement {
    let (dot, dot_fill, label_on) = (marked.clone(), marked.clone(), marked);
    let lbl_en = enabled.clone();
    detail_menu_item(enabled, close_on_select, on_select)
        .child(
            view()
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(move || if dot() { accent_blue() } else { fg_muted() })
                .bg(move || if dot_fill() { accent_blue() } else { bg_card() }),
        )
        .child(
            control_text(label)
                .flex_1()
                .min_w(px(0.0))
                .text_overflow(EllipsizeMode::Tail)
                .text_color(move || {
                    if !lbl_en() {
                        fg_muted()
                    } else if label_on() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

pub(crate) fn detail_button(
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Outline, ControlSize::Sm)
        .h(move || scaled_px(CONTROL_H))
        .px_2()
        .bg(bg_control())
        .on_press(move |_: &()| on_press())
        .child(control_text(label).text_color(fg_secondary()))
}

pub(crate) fn section_title(label: impl IntoReactive<SharedString>) -> Text {
    text(label)
        .text_size(px(TEXT_SM))
        .letter_spacing(px(TRACKING_HEADING))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg_secondary())
}

pub(crate) fn muted_line(label: impl IntoReactive<SharedString>) -> Text {
    text(label).text_size(px(TEXT_SM)).text_color(fg_muted())
}

pub(crate) fn cert_display_name(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(path)
}
