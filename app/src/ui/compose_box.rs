#[allow(unused_imports)]
use super::*;

pub(crate) fn submit_compose(
    controls: &Arc<Controls>,
    compose: Compose,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
) {
    if compose.response.get() {
        let raw_status = compose.status.get();
        if !raw_status.trim().is_empty() && parse_status_code(&raw_status).is_none() {
            return;
        }
        continue_break(controls, compose, selected, paused);
        return;
    }
    let at_req_break = paused
        .get()
        .is_some_and(|(id, side)| selected.get() == Some(id) && side == BreakSide::Request)
        || controls
            .hub
            .paused()
            .is_some_and(|(id, side)| selected.get() == Some(id) && side == BreakSide::Request);
    if at_req_break {
        continue_break(controls, compose, selected, paused);
        return;
    }
    let (method_now, url_now) = (compose.method.get(), compose.url.get());
    if selected.get().is_none() && url_now.trim().is_empty() {
        set_status(controls, StatusMsg::NeedUrl);
        return;
    }
    let sub = match build_compose_payload(compose, current_ui_lang_or_en()) {
        Ok(sub) => sub,
        Err(err) => {
            set_status(controls, StatusMsg::ReplayFailed(err));
            return;
        }
    };
    if !url_now.trim().is_empty() {
        record_compose_recent(compose, selected, &method_now, &url_now, &sub);
    }
    replay_flow(
        controls,
        selected.get(),
        ReplayOverride {
            method: Some(method_now),
            url: Some(url_now),
            headers: Some(sub.headers),
            body: Some(sub.body),
        },
    );
}

fn record_compose_recent(
    compose: Compose,
    selected: Signal<Option<u64>>,
    method_now: &str,
    url_now: &str,
    sub: &ComposeSubmission,
) {
    let entry = (
        if method_now.trim().is_empty() {
            "GET".to_string()
        } else {
            method_now.to_string()
        },
        url_now.to_string(),
        sub.headers_text.clone(),
        sub.history_body.clone(),
    );
    compose.recent.update(|list| {
        list.retain(|item| item != &entry);
        list.insert(0, entry);
        list.truncate(config::COMPOSE_HISTORY_CAP);
    });
    let persisted = compose.recent.with_untracked(|list| {
        list.iter()
            .map(|(m, u, h, b)| config::ComposeHistoryItem {
                method: m.clone(),
                url: u.clone(),
                headers: h.clone(),
                body: b.clone(),
            })
            .collect()
    });
    let _ = save_config(|config| {
        config.compose_history = config::sanitize_compose_history(persisted);
    });
    if selected.get().is_none() {
        compose.draft_saved.set((
            "GET".to_string(),
            String::new(),
            String::new(),
            String::new(),
        ));
        compose
            .multipart_draft_saved
            .set((ComposeBodyMode::Raw, Vec::new()));
    }
}

#[derive(Clone)]
struct ComposeCtx {
    compose: Compose,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
}

pub(crate) fn compose_box(
    compose: Compose,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
) -> impl IntoElement {
    bind_escape_while(
        move || compose.composing.get(),
        nsh_core::keymap::When::Auto,
        move || reset_compose(compose),
    );
    let ctx = ComposeCtx {
        compose,
        controls,
        selected,
        paused,
    };
    let status_invalid = move || {
        compose.response.get()
            && !compose.status.get().trim().is_empty()
            && parse_status_code(&compose.status.get()).is_none()
    };
    let is_req_break = move || {
        !compose.response.get()
            && paused
                .get()
                .is_some_and(|(id, side)| selected.get() == Some(id) && side == BreakSide::Request)
    };
    view()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_strong())
        .bg(bg_card())
        .overflow_hidden()
        .child(compose_header(ctx.clone(), status_invalid, is_req_break))
        .child(
            ui_col()
                .p_3p5()
                .gap_2()
                .child(compose_target_row(
                    ctx.clone(),
                    status_invalid,
                    is_req_break,
                ))
                .child(compose_body_fields(ctx)),
        )
}

fn compose_header(
    ctx: ComposeCtx,
    status_invalid: impl Fn() -> bool + Copy + 'static,
    is_req_break: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (compose, selected, langs) = (ctx.compose, ctx.selected, ui_langs());
    let is_continue = move || compose.response.get() || is_req_break();
    let (recent_c, submit_c) = (ctx.controls.clone(), ctx.controls);
    ui_row_between()
        .flex_wrap()
        .px_3p5()
        .py_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(section_title(move || -> SharedString {
            let (zh, en) = if compose.response.get() {
                ("编辑响应", "Edit response")
            } else if is_req_break() {
                ("编辑请求", "Edit request")
            } else if selected.get().is_none() {
                ("构造请求", "New request")
            } else {
                ("编辑重发", "Edit and resend")
            };
            t(ui_lang(langs), zh, en).into()
        }))
        .child(
            ui_row()
                .gap_1p5()
                .child(when(
                    move || {
                        !compose.response.get()
                            && !is_req_break()
                            && !compose.recent.with(Vec::is_empty)
                    },
                    move || compose_recent_menu(compose, recent_c.clone()),
                ))
                .child(when(
                    move || {
                        !compose.response.get()
                            && !is_req_break()
                            && (!compose.url.get().is_empty()
                                || !compose.headers.get().is_empty()
                                || !compose.body.get().is_empty()
                                || compose.body_mode.get() == ComposeBodyMode::Multipart
                                || !compose.multipart_parts.with(Vec::is_empty))
                    },
                    move || compose_clear_button(compose),
                ))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Sm)
                        .h(move || scaled_px(26.0))
                        .px_2p5()
                        .on_press(move |_: &()| reset_compose(compose))
                        .child(control_text(tr("取消", "Cancel")).text_color(fg_secondary())),
                )
                .child(compose_submit_button(
                    submit_c,
                    compose,
                    selected,
                    ctx.paused,
                    status_invalid,
                    is_continue,
                )),
        )
}

fn compose_submit_button(
    submit_c: Arc<Controls>,
    compose: Compose,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    status_invalid: impl Fn() -> bool + Copy + 'static,
    is_continue: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .tooltip(ui_tooltip(move || -> SharedString {
            if is_continue() {
                t(
                    ui_lang(langs),
                    "Cmd/Ctrl+Enter 放行",
                    "Cmd/Ctrl+Enter to continue",
                )
            } else {
                t(
                    ui_lang(langs),
                    "Cmd/Ctrl+Enter 发送",
                    "Cmd/Ctrl+Enter to send",
                )
            }
            .into()
        }))
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .h(move || scaled_px(26.0))
                .px_2p5()
                .bg(move || ui_pick(status_invalid(), bg_control(), accent_blue()))
                .hover(move |s| {
                    s.bg(move || ui_pick(status_invalid(), bg_control(), accent_blue_hover()))
                })
                .active(move |s| {
                    s.bg(move || ui_pick(status_invalid(), bg_control(), accent_blue_active()))
                })
                .disabled(status_invalid)
                .disabled_style(|s| s.opacity(0.55))
                .on_press(move |_: &()| submit_compose(&submit_c, compose, selected, paused))
                .child(
                    control_text(move || -> SharedString {
                        if is_continue() {
                            t(ui_lang(langs), "放行", "Continue")
                        } else {
                            t(ui_lang(langs), "发送", "Send")
                        }
                        .into()
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || ui_pick(status_invalid(), fg_muted(), fg_on_accent())),
                ),
        )
}

fn compose_target_row(
    ctx: ComposeCtx,
    status_invalid: impl Fn() -> bool + Copy + 'static,
    is_req_break: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let compose = ctx.compose;
    let (status_c, req_c) = (ctx.clone(), ctx);
    ui_row()
        .gap_1p5()
        .child(when(
            move || compose.response.get(),
            move || compose_status_input(status_c.clone(), status_invalid),
        ))
        .child(when(
            move || !compose.response.get(),
            move || {
                let brk_c = req_c.clone();
                when(is_req_break, move || compose_locked_target(compose))
                    .otherwise(move || compose_editable_target(brk_c.clone()))
            },
        ))
}

fn compose_status_input(
    ctx: ComposeCtx,
    status_invalid: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (compose, touch_c, submit_c) = (ctx.compose, ctx.controls.clone(), ctx.controls.clone());
    let (selected, paused) = (ctx.selected, ctx.paused);
    ui_row()
        .gap_2()
        .child(control_text(tr("状态码", "Status code")).text_color(fg_secondary()))
        .child(
            view().w(px(88.0)).flex_shrink_0().child(
                compose_input_on(compose.status, "200", 30.0, false, move |text| {
                    touch_c.hub.touch_break();
                    compose.status.set(text.to_string());
                })
                .border_color(move || ui_pick(status_invalid(), status_err_fg(), border_control()))
                .focus(move |style| {
                    style.border_color(move || {
                        ui_pick(status_invalid(), status_err_fg(), accent_blue())
                    })
                })
                .on_submit(move |text: &str| {
                    compose.status.set(text.to_string());
                    if !status_invalid() {
                        continue_break(&submit_c, compose, selected, paused);
                    }
                }),
            ),
        )
}

fn compose_locked_target(compose: Compose) -> impl IntoElement {
    ui_row()
        .flex_1()
        .min_w(px(0.0))
        .h(px(30.0))
        .gap_2()
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .child(
            view()
                .px_2()
                .py_0p5()
                .flex_shrink_0()
                .rounded(px(RADIUS_SM))
                .bg(move || method_bg(&compose.method.get()))
                .child(
                    ui_mono_xs(move || compose.method.get())
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || method_fg(&compose.method.get())),
                ),
        )
        .child(
            mono(move || compose.url.get())
                .flex_1()
                .min_w(px(0.0))
                .number_of_lines(1)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(px(TEXT_SM))
                .text_color(fg_secondary()),
        )
}

fn compose_method_picker(compose: Compose, controls: Arc<Controls>) -> impl IntoElement {
    const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
    let method_open = signal(false);
    bind_escape_while(
        move || method_open.get(),
        nsh_core::keymap::When::Always,
        move || method_open.set(false),
    );
    let trigger = ui_control_trigger(move || method_open.get())
        .w(px(26.0))
        .h(move || scaled_px(30.0))
        .px_0()
        .gap_0()
        .justify_center()
        .label(tr("选择 HTTP 方法", "Pick HTTP method"))
        .tooltip(label_tip("选择常用 HTTP 方法", "Pick HTTP method"))
        .child(glyph(
            || Glyph::Chevron,
            move || {
                color(ui_pick(
                    method_open.get(),
                    accent_blue_text(),
                    fg_secondary(),
                ))
            },
        ));

    select()
        .items(move || {
            METHODS
                .iter()
                .map(|&m| SelectItem::new(m, m))
                .collect::<Vec<_>>()
        })
        .value(move || {
            let cur = compose.method.get();
            METHODS
                .iter()
                .find(|m| cur.trim().eq_ignore_ascii_case(m))
                .map(|&m| SharedString::new_static(m))
        })
        .open(move || Some(method_open.get()))
        .on_open_change(move |ev: &SelectEvent| {
            if let SelectEvent::OpenChange(next, _) = ev {
                method_open.set(*next);
            }
        })
        .on_change(move |value: &Option<SharedString>| {
            if let Some(m) = value.as_ref() {
                controls.hub.touch_break();
                compose.method.set(m.to_string());
            }
        })
        .cover(false)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .accessibility_label(tr_opt("选择 HTTP 方法", "Pick HTTP method"))
        .popup_style(|s| {
            let nested = use_context::<InsideModalSurface>().is_some();
            ui_popup_style_for(s, Placement::Bottom, Align::Start, nested).w(px(124.0))
        })
        .popup_starting_style(|s| ui_popup_starting_style_for(s, Placement::Bottom, Align::Start))
        .popup_ending_style(|s| ui_popup_ending_style_for(s, Placement::Bottom, Align::Start))
        .list_style(|s| s.max_h(px(220.0)).p_1())
        .item_class("focus:bg-accent hover:bg-accent")
        .item_style(|s| {
            s.w_full()
                .h(px(26.0))
                .px_2()
                .rounded(px(RADIUS_MD))
                .flex_row()
                .items_center()
                .selected(|sel| sel.bg(accent_blue_soft()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
        })
        .render_item(move |entry: &SelectEntry| {
            let val_for_color = entry.value.clone();
            let val_for_check = entry.value.clone();
            ui_row_between()
                .w_full()
                .child(
                    ui_mono_xs(entry.title.clone())
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || {
                            if compose
                                .method
                                .get()
                                .trim()
                                .eq_ignore_ascii_case(val_for_color.as_ref())
                            {
                                accent_blue_text()
                            } else {
                                method_fg(val_for_color.as_ref())
                            }
                        }),
                )
                .child(when(
                    move || {
                        compose
                            .method
                            .get()
                            .trim()
                            .eq_ignore_ascii_case(val_for_check.as_ref())
                    },
                    move || {
                        glyph_px(
                            ControlSize::Xs.icon_size(),
                            || Glyph::Check,
                            || color(accent_blue_text()),
                        )
                    },
                ))
        })
        .trigger(trigger)
}

fn compose_editable_target(ctx: ComposeCtx) -> impl IntoElement {
    let (compose, m_c, pick_c, url_c, submit_c) = (
        ctx.compose,
        ctx.controls.clone(),
        ctx.controls.clone(),
        ctx.controls.clone(),
        ctx.controls,
    );
    let (selected, paused) = (ctx.selected, ctx.paused);
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .gap_1p5()
        .child(
            ui_row()
                .gap_1()
                .flex_shrink_0()
                .child(view().w(px(76.0)).child(compose_input_on(
                    compose.method,
                    "POST",
                    30.0,
                    false,
                    move |text| {
                        m_c.hub.touch_break();
                        compose.method.set(text.to_string());
                    },
                )))
                .child(compose_method_picker(compose, pick_c)),
        )
        .child(
            view().flex_1().min_w(px(0.0)).child(
                compose_input_on(
                    compose.url,
                    tr(
                        "https://example.com/path，或粘贴 curl",
                        "https://example.com/path, or paste curl",
                    ),
                    30.0,
                    false,
                    move |text| {
                        url_c.hub.touch_break();
                        apply_url_edit(compose, text);
                    },
                )
                .on_submit(move |text: &str| {
                    submit_c.hub.touch_break();
                    let was_curl = looks_like_curl(text);
                    apply_url_edit(compose, text);
                    if !was_curl {
                        submit_compose(&submit_c, compose, selected, paused);
                    }
                }),
            ),
        )
}

fn compose_labeled_field(
    compose: Compose,
    res_label: (&'static str, &'static str),
    req_label: (&'static str, &'static str),
    field: impl IntoElement,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_col()
        .w_full()
        .gap_1()
        .child(
            ui_xs(move || -> SharedString {
                let (zh, en) = if compose.response.get() {
                    res_label
                } else {
                    req_label
                };
                t(ui_lang(langs), zh, en).into()
            })
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(fg_secondary()),
        )
        .child(field)
}

fn compose_body_fields(ctx: ComposeCtx) -> impl IntoElement {
    let compose = ctx.compose;
    let langs = ui_langs();
    let (hdr_c, mode_c, mp_c, body_c) = (
        ctx.controls.clone(),
        ctx.controls.clone(),
        ctx.controls.clone(),
        ctx.controls,
    );
    ui_col()
        .w_full()
        .gap_2()
        .child(compose_labeled_field(
            compose,
            ("响应头（Name: Value）", "Response headers (Name: Value)"),
            ("请求头（Name: Value）", "Request headers (Name: Value)"),
            compose_editor(
                compose.headers,
                tr("一行一个 Name: value", "One Name: value per line"),
                120.0,
                "plaintext",
                hdr_c,
            ),
        ))
        .child(
            ui_col()
                .w_full()
                .gap_1()
                .child(
                    ui_row_between()
                        .flex_wrap()
                        .gap_1p5()
                        .child(
                            ui_xs(move || -> SharedString {
                                let (zh, en) = if compose.response.get() {
                                    ("响应正文", "Response body")
                                } else {
                                    ("请求正文", "Request body")
                                };
                                t(ui_lang(langs), zh, en).into()
                            })
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(fg_secondary()),
                        )
                        .child(when(
                            move || !compose.response.get(),
                            move || compose_body_mode_switch(compose, mode_c.clone()),
                        )),
                )
                .child(
                    when(
                        move || {
                            !compose.response.get()
                                && compose.body_mode.get() == ComposeBodyMode::Multipart
                        },
                        move || compose_multipart_builder(compose, mp_c.clone()),
                    )
                    .otherwise(move || {
                        compose_body_editor(
                            compose.body,
                            compose.headers,
                            tr("body", "body"),
                            160.0,
                            body_c.clone(),
                        )
                    }),
                ),
        )
}

fn guarded_compose_editor<L, Ml>(
    value: Signal<String>,
    language: L,
    placeholder: impl Fn() -> String + 'static,
    height: f32,
    controls: Arc<Controls>,
) -> impl IntoElement
where
    L: nsh_core::element::IntoProp<Option<SharedString>, Ml>,
{
    ensure_highlighters_registered();
    guard_culled_pointer_events(view())
        .w_full()
        .h(px(height))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            editor()
                .value(move || SharedString::from(value.get()))
                .language(language)
                .placeholder(move || SharedString::from(placeholder()))
                .line_numbers(true)
                .folding(true)
                .soft_wrap(true)
                .font_size(move || scaled_px(12.0))
                .line_height(move || scaled_px(18.0))
                .scroll_beyond_last_line(false)
                .on_change(move |change: &nsh_base::EditorChange| {
                    controls.hub.touch_break();
                    value.set(change.value.to_string());
                })
                .size_full(),
        )
}

pub(crate) fn compose_body_editor(
    value: Signal<String>,
    headers: Signal<String>,
    placeholder: impl Fn() -> String + 'static,
    height: f32,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let lang = move || {
        let parsed = parse_header_text(&headers.get());
        let ct = present::content_type(&parsed);
        SharedString::from(present::editor_language(ct, &value.get()).unwrap_or("plaintext"))
    };
    guarded_compose_editor(value, lang, placeholder, height, controls)
}

pub(crate) fn compose_editor(
    value: Signal<String>,
    placeholder: impl Fn() -> String + 'static,
    height: f32,
    language: &'static str,
    controls: Arc<Controls>,
) -> impl IntoElement {
    guarded_compose_editor(value, language, placeholder, height, controls)
}

pub(crate) fn compose_input_on(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    let placeholder_rx = placeholder.into_reactive();
    let label_rx = placeholder_rx.clone();
    ui_text_input_sized(
        value,
        move || SharedString::from(label_rx.get()),
        placeholder_rx,
        height,
        multiline,
        on_change,
    )
}

pub(crate) fn lan_toggle(on: Signal<bool>, controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let lan_label = move || -> SharedString {
        let (zh, en) = if on.get() {
            ("局域网 开", "LAN on")
        } else {
            ("局域网 关", "LAN off")
        };
        t(ui_lang(langs), zh, en).into()
    };
    ui_compact_switch(
        move || on.get(),
        move || Some(lan_label()),
        move |next| {
            on.set(next);
            set_bool(&controls.listen_all, next);
            if let Err(err) = store_listen_all(next) {
                set_status(
                    &controls,
                    StatusMsg::PrefUnsaved {
                        name: PrefName::Lan,
                        err: err.to_string(),
                    },
                );
            }
        },
    )
    .h(px(24.0))
    .px_1p5()
    .gap_1p5()
    .rounded(px(RADIUS_MD))
    .flex_row()
    .items_center()
    .hover(|s| s.bg(bg_control_hover()))
    .active(|s| s.bg(bg_control_active()))
    .transition_colors()
    .duration(move || motion_ms(MOTION_INSTANT_MS))
    .ease_out()
    .child(
        ui_xs(lan_label)
            .number_of_lines(1)
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || ui_pick(on.get(), fg_primary(), fg_muted())),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn prompt_import_har(controls: Arc<Controls>) {
    spawn_detached(async move {
        let dialog = open_files_dialog().filter(nsh_core::file_dialog::FileFilter::new(
            "HAR / Charles (.chlsj)",
            ["har", "chlsj"],
        ));
        match pick_paths_after_paint(dialog).await {
            DialogOutcome::Picked(paths) => {
                for path in paths {
                    let text = path.to_string_lossy();
                    if path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("chlsj"))
                    {
                        import_chlsj_file(&controls, &text);
                    } else {
                        import_har_file(&controls, &text);
                    }
                }
            }
            DialogOutcome::Cancelled | DialogOutcome::Busy => {}
            DialogOutcome::Failed(err) => set_status(&controls, StatusMsg::ImportFailed(err)),
        }
    });
}

fn compose_clear_button(compose: Compose) -> impl IntoElement {
    ui_timed_confirm_danger_button(
        ControlSize::Sm,
        tr("清空", "Clear"),
        tr("确认清空？", "Confirm clear?"),
        move || clear_compose_draft(compose),
    )
    .h(move || scaled_px(26.0))
    .px_2p5()
}

fn compose_recent_menu(compose: Compose, controls: Arc<Controls>) -> impl IntoElement {
    let (recent_open, confirm_clear) = (signal(false), signal(false));
    bind_escape_while(
        move || recent_open.get(),
        nsh_core::keymap::When::Always,
        move || recent_open.set(false),
    );
    let trigger = ui_control_trigger(move || recent_open.get())
        .h(move || scaled_px(CONTROL_H))
        .px_2()
        .gap_1()
        .child(glyph_px(
            12.0,
            || Glyph::History,
            move || {
                color(ui_pick(
                    recent_open.get(),
                    accent_blue_text(),
                    fg_secondary(),
                ))
            },
        ))
        .child(
            control_text(tr("最近", "Recent"))
                .text_color(move || ui_pick(recent_open.get(), accent_blue_text(), fg_secondary())),
        );
    ui_popover_with(recent_open, Placement::Bottom, Align::End, move |next| {
        if !next {
            confirm_clear.set(false);
        }
    })
    .offset(px(4.0))
    .trigger(trigger)
    .child(
        view()
            .w(px(360.0))
            .max_h(px(312.0))
            .p_1()
            .child(
                scroll()
                    .w_full()
                    .max_h(px(268.0))
                    .child(view().w_full().gap_0p5().child(each(
                        compose.recent,
                        |(m, u, h, b)| format!("{m}\t{u}\t{h}\t{b}"),
                        move |item, _| {
                            compose_recent_row(item, compose, recent_open, confirm_clear)
                        },
                    ))),
            )
            .child(compose_recent_footer(
                compose,
                controls,
                recent_open,
                confirm_clear,
            )),
    )
}

fn compose_recent_row(
    item: ReadSignal<(String, String, String, String)>,
    compose: Compose,
    recent_open: Signal<bool>,
    confirm_clear: Signal<bool>,
) -> impl IntoElement {
    ui_row_button(
        || false,
        move || {
            let (m, u, h, b) = item.get();
            set_compose_draft(compose, m, u, h, b);
            confirm_clear.set(false);
            recent_open.set(false);
        },
    )
    .justify_start()
    .px_2()
    .gap_1p5()
    .child(
        ui_mono_xs(move || SharedString::from(item.with(|it| it.0.clone())))
            .flex_shrink_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || item.with(|it| method_fg(&it.0))),
    )
    .child(
        mono(move || SharedString::from(item.with(|it| it.1.clone())))
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Middle)
            .text_size(px(TEXT_SM))
            .text_color(fg_primary()),
    )
}

fn compose_recent_footer(
    compose: Compose,
    controls: Arc<Controls>,
    recent_open: Signal<bool>,
    confirm_clear: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    when(
        move || !compose.recent.with(Vec::is_empty),
        move || {
            let c = controls.clone();
            ui_row_between()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(border_subtle())
                .child(ui_muted_xs(move || -> SharedString {
                    let count = compose.recent.with(Vec::len);
                    match ui_lang(langs) {
                        Lang::Zh => format!("最近 {count} 条"),
                        Lang::En => format!("{count} recent"),
                    }
                    .into()
                }))
                .child(
                    ui_confirm_danger_button(
                        ControlSize::Xs,
                        move || confirm_clear.get(),
                        tr("清空历史", "Clear history"),
                        tr("确认清空？", "Confirm clear?"),
                        move || {
                            if !confirm_clear.get_untracked() {
                                confirm_clear.set(true);
                                return;
                            }
                            confirm_clear.set(false);
                            compose.recent.set(Vec::new());
                            let _ = save_config(|config| config.compose_history.clear());
                            recent_open.set(false);
                            set_status(&c, StatusMsg::ComposeHistoryCleared);
                        },
                    )
                    .accessibility_label(move || -> Option<SharedString> {
                        let lang = ui_lang(langs);
                        let s = if confirm_clear.get() {
                            t(
                                lang,
                                "再次点击确认清空构造历史",
                                "Click again to clear compose history",
                            )
                        } else {
                            t(lang, "清空历史", "Clear history")
                        };
                        Some(s.into())
                    }),
                )
        },
    )
}
