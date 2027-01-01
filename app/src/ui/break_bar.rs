#[allow(unused_imports)]
use super::*;

fn broken_config_msg(
    config_broken: Signal<Option<String>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_selectable_text(
        text(move || -> SharedString {
            let err = config_broken.get().unwrap_or_default();
            let cfg_path = lock_string(&controls.config_path);
            let file_name = if cfg_path.is_empty() {
                "config.toml"
            } else {
                cert_display_name(&cfg_path)
            };
            match ui_lang(langs) {
                Lang::Zh => {
                    format!("{file_name} 格式错误，当前更改无法保存（原文件已保留）：{err}").into()
                }
                Lang::En => format!(
                    "{file_name} is invalid; changes cannot be saved (original file kept): {err}"
                )
                .into(),
            }
        })
        .flex_1()
        .min_w(px(0.0))
        .number_of_lines(2)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(px(TEXT_SM))
        .font_weight(UI_WEIGHT_MEDIUM)
        .text_color(status_warn_fg()),
    )
}

fn broken_config_dismiss_btn(config_broken_dismissed: Signal<bool>) -> impl IntoElement {
    view()
        .flex_shrink_0()
        .tooltip(label_tip(
            "暂时收起（可从底部状态栏重新打开）",
            "Dismiss (reopen from status bar)",
        ))
        .child(
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Sm)
                .w(move || scaled_px(CONTROL_H))
                .h(move || scaled_px(CONTROL_H))
                .accessibility_label(tr_opt("隐藏横幅", "Dismiss banner"))
                .on_press(move |_: &()| config_broken_dismissed.set(true))
                .child(glyph_px(12.0, || Glyph::Close, || color(status_warn_fg()))),
        )
}

pub(crate) fn config_broken_bar(
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
    profiles: ProfileSignals,
    port_text: Signal<String>,
    listen_all: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (msg_c, copy_c, reset_c, langs) =
        (controls.clone(), controls.clone(), controls, ui_langs());
    ui_row()
        .min_h(px(40.0))
        .pl(px(LIST_INSET))
        .pr_3()
        .py_1p5()
        .gap_2()
        .flex_wrap()
        .bg(status_warn_bg())
        .border_b_1()
        .border_b_color(status_warn_fg())
        .child(
            ui_row()
                .flex_1()
                .min_w(px(220.0))
                .gap_2()
                .child(glyph_px(14.0, || Glyph::Alert, || color(status_warn_fg())))
                .child(broken_config_msg(config_broken, msg_c)),
        )
        .child(
            ui_row()
                .gap_1p5()
                .child(detail_button(tr("复制路径", "Copy path"), move || {
                    let path = lock_string(&copy_c.config_path);
                    let target = if path.is_empty() {
                        "config.toml".to_string()
                    } else {
                        path
                    };
                    set_clipboard(target.clone());
                    set_status(&copy_c, StatusMsg::CopiedConfigPath(target));
                }))
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .h(move || scaled_px(CONTROL_H))
                        .px_2p5()
                        .on_press(move |_: &()| {
                            reset_broken_config_action(
                                reset_c.clone(),
                                config_broken,
                                config_broken_dismissed,
                                profiles,
                                port_text,
                                listen_all,
                                langs,
                            );
                        })
                        .child(
                            control_text(tr("备份并重置", "Backup & reset"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_on_accent()),
                        ),
                )
                .child(broken_config_dismiss_btn(config_broken_dismissed)),
        )
}

fn finish_broken_config_reset(
    controls: &Controls,
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
    backup: String,
) {
    *controls
        .config_error
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = None;
    config_broken.set(None);
    config_broken_dismissed.set(false);
    set_status(controls, StatusMsg::ConfigReset { backup });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn reset_broken_config_action(
    controls: Arc<Controls>,
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
    profiles: ProfileSignals,
    port_text: Signal<String>,
    listen_all: Signal<bool>,
    langs: Signal<Option<Lang>>,
) {
    let dev = config::is_dev_mode();
    let mut current = config::Config::default_for(dev);
    current.listen_port =
        present::parse_port(&port_text.get()).unwrap_or_else(|| lock_port(&controls.listen_port));
    current.listen_all = listen_all.get();
    current.use_system_proxy = lock_bool(&controls.use_system_proxy);
    current.language = config::language_name(langs.get());
    current.active_profile = profiles.name.get();
    current.filter = profiles.filter.get();
    current.bypass_hosts = profiles.bypass.get();
    current.rules = profiles.rules.get();
    current.upstream_proxy = profiles.upstream.get();
    current.rules_enabled = profiles.rules_on.get();
    current.breaks_enabled = profiles.breaks_on.get();
    current.show_tunnel_failures = profiles.show_tunnels.get();
    current.proxy_auth = profiles.proxy_auth.get();
    current.relay_url = profiles.relay_url.get();
    current.relay_token = lock_string(&controls.relay_token);
    current.relay_accept = profiles.relay_accept.get();
    current.list_width = profiles.list_width.get().round() as u32;
    current.saved_profiles = profiles.saved.get();
    current.profile_history = profiles.history.get();
    current.redact_export = lock_bool(&controls.redact_export);
    current.redact_strict = lock_bool(&controls.redact_strict);
    current.redact_fields = lock_string(&controls.redact_fields);
    current.capturing = lock_bool(&controls.running);
    let win_size = window();
    if win_size.width.0.is_finite()
        && win_size.height.0.is_finite()
        && win_size.width.0 > 0.0
        && win_size.height.0 > 0.0
    {
        current.window_width = config::clamp_window_width(win_size.width.0.round() as u32);
        current.window_height = config::clamp_window_height(win_size.height.0.round() as u32);
    }
    match config::backup_and_reset_mode(&ca::data_dir(), dev, &current) {
        Ok(backup) => finish_broken_config_reset(
            &controls,
            config_broken,
            config_broken_dismissed,
            backup.display().to_string(),
        ),
        Err(err) => set_status(&controls, StatusMsg::SaveFailed(err.to_string())),
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn reset_broken_config_action(
    controls: Arc<Controls>,
    config_broken: Signal<Option<String>>,
    config_broken_dismissed: Signal<bool>,
    _profiles: ProfileSignals,
    _port_text: Signal<String>,
    _listen_all: Signal<bool>,
    _langs: Signal<Option<Lang>>,
) {
    nsh_core::prelude::Owner::detached().run(|| {
        spawn(async move {
            let req = HttpRequest::post("api/hub", b"{\"op\":\"reset_broken_config\"}".to_vec())
                .header("content-type", "application/json");
            match fetch(req).await {
                Ok(res) => {
                    let v: serde_json::Value =
                        serde_json::from_str(&res.text()).unwrap_or(serde_json::json!({}));
                    if res.ok() {
                        let backup = v
                            .get("backup")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("config.toml.broken")
                            .to_string();
                        finish_broken_config_reset(
                            &controls,
                            config_broken,
                            config_broken_dismissed,
                            backup,
                        );
                    } else {
                        let err = v
                            .get("error")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("reset failed")
                            .to_string();
                        set_status(&controls, StatusMsg::SaveFailed(err));
                    }
                }
                Err(err) => set_status(&controls, StatusMsg::SaveFailed(err)),
            }
        });
    });
}

const BREAK_QUEUE_LIMIT: usize = 8;

fn paused_flow_summary(controls: &Controls, id: u64) -> String {
    controls.hub.with_session(|s| {
        let Some(flow) = s.get(id) else {
            return String::new();
        };
        let target = truncate_tail(&format!("{}{}", flow.host, flow.path), 34);
        match (flow.method.is_empty(), target.is_empty()) {
            (true, _) => target,
            (false, true) => flow.method.clone(),
            (false, false) => format!("{} {target}", flow.method),
        }
    })
}

fn truncate_tail(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_break_banner_text(
    controls: &Controls,
    paused: Option<(u64, BreakSide)>,
    count: usize,
    ttl_secs: Option<u64>,
    lang: Lang,
) -> SharedString {
    let Some((id, side)) = paused else {
        return "".into();
    };
    let queue_sfx = if count > 1 {
        match lang {
            Lang::Zh => format!("（1 / {count}，上限 {BREAK_QUEUE_LIMIT}）"),
            Lang::En => format!(" (1 / {count}, max {BREAK_QUEUE_LIMIT})"),
        }
    } else {
        String::new()
    };
    let ttl_sfx = match ttl_secs {
        Some(s) if s <= 15 => match lang {
            Lang::Zh => format!(" · 剩 {s}s"),
            Lang::En => format!(" · {s}s left"),
        },
        _ => String::new(),
    };
    let which = match side {
        BreakSide::Request => t(lang, "停在请求断点", "paused on request"),
        BreakSide::Response => t(lang, "停在响应断点", "paused on response"),
    };
    let ctx = paused_flow_summary(controls, id);
    if ctx.is_empty() {
        format!(
            "{} #{id} {which}{queue_sfx}{ttl_sfx}",
            t(lang, "流量", "Flow")
        )
    } else {
        format!("#{id} {ctx} · {which}{queue_sfx}{ttl_sfx}")
    }
    .into()
}

fn bind_break_ttl_ticker(
    paused: Signal<Option<(u64, BreakSide)>>,
    ttl_c: Arc<Controls>,
) -> Signal<Option<u64>> {
    let ttl_secs = signal(ttl_c.hub.paused_remaining_secs());
    let ttl_job = stored(None::<Spawned<()>>);
    effect(move || {
        let _ = paused.get();
        let remaining = ttl_c.hub.paused_remaining_secs();
        untracked(|| ttl_secs.set(remaining));
        if ttl_job.with(|j| j.is_none()) {
            let tick_c = ttl_c.clone();
            ttl_job.replace(Some(set_interval(Duration::from_secs(1), move || {
                ttl_secs.set(tick_c.hub.paused_remaining_secs());
            })));
        }
    });
    ttl_secs
}

fn break_view_button(
    paused: Signal<Option<(u64, BreakSide)>>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    when(
        move || {
            paused
                .get()
                .is_some_and(|(id, _)| selected.get() != Some(id))
        },
        move || {
            view()
                .flex_shrink_0()
                .tooltip(label_tip(
                    "在列表中选中并查看此暂停流量",
                    "Select and inspect paused flow",
                ))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .px_2()
                        .border_color(status_warn_fg())
                        .bg(bg_card())
                        .hover(|s| s.bg(status_warn_bg_hover()))
                        .on_press(move |_: &()| {
                            if let Some((id, _)) = paused.get() {
                                selected.set(Some(id));
                            }
                        })
                        .child(
                            ui_xs(tr("查看", "View"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(status_warn_fg()),
                        ),
                )
        },
    )
}

fn break_drop_button(
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    drop_c: Arc<Controls>,
) -> impl IntoElement {
    view()
        .ml_2()
        .flex_shrink_0()
        .tooltip(label_tip(
            "中断并丢弃当前断点连接",
            "Drop and abort the paused connection",
        ))
        .child(
            ui_button(ButtonVariant::Danger, ControlSize::Sm)
                .h(move || scaled_px(CONTROL_H))
                .px_2p5()
                .on_press(move |_: &()| {
                    let paused_now = drop_c.hub.paused().or_else(|| paused.get());
                    if !break_action_allowed(paused_now.map(|(id, _)| id)) {
                        return;
                    }
                    if compose.composing.get()
                        && compose
                            .paused_id
                            .get()
                            .is_some_and(|pid| paused_now.is_some_and(|(id, _)| id == pid))
                    {
                        reset_compose(compose);
                    }
                    let _ = drop_c.hub.resolve_break(BreakDecision {
                        drop: true,
                        headers: None,
                        body: None,
                        status: None,
                    });
                })
                .child(
                    control_text(tr("丢弃", "Drop"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_on_accent()),
                ),
        )
}

fn break_actions_row(
    paused: Signal<Option<(u64, BreakSide)>>,
    paused_count: Signal<usize>,
    compose: Compose,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (release_c, all_c, drop_c) = (controls.clone(), controls.clone(), controls);
    ui_row()
        .gap_1p5()
        .child(
            view()
                .flex_shrink_0()
                .tooltip(label_tip(
                    "放行当前断点流量（若已编辑则会应用修改；60 秒未操作将自动放行）",
                    "Continue paused flow with current edits (auto-continues after 60s)",
                ))
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .h(move || scaled_px(CONTROL_H))
                        .px_2p5()
                        .on_press(move |_: &()| {
                            continue_break(&release_c, compose, selected, paused)
                        })
                        .child(
                            control_text(tr("放行", "Continue"))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_on_accent()),
                        ),
                ),
        )
        .child(when(
            move || paused_count.get() > 1,
            move || {
                let controls = all_c.clone();
                view()
                    .tooltip(label_tip(
                        "一次放行全部排队中的断点流量",
                        "Continue all queued paused flows",
                    ))
                    .child(detail_button(
                        tr("全部放行", "Continue all"),
                        move || {
                            if !break_all_allowed() {
                                return;
                            }
                            if compose.composing.get() && compose.paused_id.get().is_some() {
                                reset_compose(compose);
                            }
                            controls.hub.resolve_all_breaks();
                        },
                    ))
            },
        ))
        .child(break_drop_button(paused, compose, drop_c))
}

fn break_queue_chip(
    item: ReadSignal<(u64, BreakSide)>,
    index: ReadSignal<usize>,
    compose: Compose,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (click_c, label_c, langs) = (controls.clone(), controls, ui_langs());
    let is_head = move || index.get() == 0;
    view()
        .max_w(px(260.0))
        .tooltip(label_tip(
            "点击切换处理此排队断点（最多排队 8 条）",
            "Focus queued breakpoint (up to 8 queued)",
        ))
        .child(
            button()
                .selected(is_head)
                .h(px(ControlSize::Xs.height()))
                .max_w(px(260.0))
                .overflow_hidden()
                .px_2()
                .flex_row()
                .items_center()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(move || ui_pick(is_head(), accent_blue_border(), border_control()))
                .bg(move || ui_pick(is_head(), accent_blue_soft(), bg_control()))
                .hover(move |s| {
                    s.bg(move || ui_pick(is_head(), accent_blue_soft_hover(), bg_control_hover()))
                })
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .on_press(move |_: &()| {
                    let id = item.with(|pair| pair.0);
                    focus_queued_break(&click_c, id, selected, compose);
                })
                .child(
                    ui_xs(move || -> SharedString {
                        let (id, side) = item.with(|pair| *pair);
                        let which = match side {
                            BreakSide::Request => t(ui_lang(langs), "请求", "Req"),
                            BreakSide::Response => t(ui_lang(langs), "响应", "Res"),
                        };
                        let ctx = paused_flow_summary(&label_c, id);
                        if ctx.is_empty() {
                            format!("#{id} {which}")
                        } else {
                            format!("#{id} {ctx} · {which}")
                        }
                        .into()
                    })
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .tabular_nums()
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || ui_pick(is_head(), accent_blue_text(), fg_secondary())),
                ),
        )
}

pub(crate) fn break_bar(
    paused: Signal<Option<(u64, BreakSide)>>,
    paused_count: Signal<usize>,
    paused_queue: Signal<Vec<(u64, BreakSide)>>,
    compose: Compose,
    selected: Signal<Option<u64>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (banner_c, ttl_c, langs) = (controls.clone(), controls.clone(), ui_langs());
    let ttl_secs = bind_break_ttl_ticker(paused, ttl_c);
    let (actions_c, chip_c) = (controls.clone(), controls);
    view()
        .min_h(px(40.0))
        .pl(px(LIST_INSET))
        .pr_3()
        .py_1p5()
        .gap_1p5()
        .bg(status_warn_bg())
        .border_b_1()
        .border_b_color(status_warn_fg())
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .child(
                    ui_row()
                        .flex_1()
                        .min_w(px(180.0))
                        .gap_1p5()
                        .child(
                            text(move || {
                                format_break_banner_text(
                                    &banner_c,
                                    paused.get(),
                                    paused_count.get(),
                                    ttl_secs.get(),
                                    ui_lang(langs),
                                )
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .text_size(px(TEXT_SM))
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(status_warn_fg()),
                        )
                        .child(break_view_button(paused, selected)),
                )
                .child(break_actions_row(
                    paused,
                    paused_count,
                    compose,
                    selected,
                    actions_c,
                )),
        )
        .child(when(
            move || paused_queue.with(|q| q.len() > 1),
            move || {
                let controls = chip_c.clone();
                ui_row().flex_wrap().gap_1().child(each(
                    move || paused_queue.get(),
                    |item| (item.0, matches!(item.1, BreakSide::Response)),
                    move |item, index| {
                        break_queue_chip(item, index, compose, selected, controls.clone())
                    },
                ))
            },
        ))
}

pub(crate) fn focus_queued_break(
    controls: &Controls,
    id: u64,
    selected: Signal<Option<u64>>,
    compose: Compose,
) {
    let already =
        selected.get() == Some(id) && controls.hub.paused().is_some_and(|(cur, _)| cur == id);
    if !controls.hub.promote_break(id) {
        return;
    }
    if !already && compose.composing.get() && compose.paused_id.get().is_some() {
        reset_compose(compose);
    }
    selected.set(Some(id));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) static LAST_BREAK_RESOLVE: Mutex<Option<(u64, Instant)>> = Mutex::new(None);
#[cfg(not(target_arch = "wasm32"))]
pub(crate) static LAST_BREAK_ALL: Mutex<Option<Instant>> = Mutex::new(None);
#[cfg(target_arch = "wasm32")]
pub(crate) static LAST_BREAK_RESOLVE: Mutex<Option<(u64, SystemTime)>> = Mutex::new(None);
#[cfg(target_arch = "wasm32")]
pub(crate) static LAST_BREAK_ALL: Mutex<Option<SystemTime>> = Mutex::new(None);

#[cfg(not(target_arch = "wasm32"))]
fn break_clock_now() -> Instant {
    Instant::now()
}

#[cfg(target_arch = "wasm32")]
fn break_clock_now() -> SystemTime {
    clock::now()
}

pub(crate) fn break_action_allowed(flow_id: Option<u64>) -> bool {
    let now = break_clock_now();
    let mut lock = LAST_BREAK_RESOLVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = flow_id {
        if let Some((last_id, last_time)) = *lock
            && last_id == id
            && debounce_elapsed(now, last_time) < Duration::from_millis(300)
        {
            return false;
        }
        *lock = Some((id, now));
    }
    true
}

pub(crate) fn break_all_allowed() -> bool {
    let now = break_clock_now();
    let mut lock = LAST_BREAK_ALL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(last_time) = *lock
        && debounce_elapsed(now, last_time) < Duration::from_millis(300)
    {
        return false;
    }
    *lock = Some(now);
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn debounce_elapsed(now: Instant, earlier: Instant) -> Duration {
    now.duration_since(earlier)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn debounce_elapsed(now: SystemTime, earlier: SystemTime) -> Duration {
    now.duration_since(earlier).unwrap_or_default()
}

pub(crate) fn continue_break(
    controls: &Controls,
    compose: Compose,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
) {
    let current_paused = controls.hub.paused().or_else(|| paused.get());
    if !break_action_allowed(current_paused.map(|(id, _)| id)) {
        return;
    }
    let edited = compose.composing.get()
        && current_paused.is_some_and(|(id, side)| {
            (compose.paused_id.get() == Some(id) || selected.get() == Some(id))
                && compose.response.get() == matches!(side, BreakSide::Response)
        });
    let decision = if edited {
        let sub = match build_compose_payload(compose, current_ui_lang_or_en()) {
            Ok(sub) => sub,
            Err(err) => {
                set_status(controls, StatusMsg::ReplayFailed(err));
                return;
            }
        };
        BreakDecision {
            drop: false,
            headers: Some(sub.headers),
            body: Some(sub.body),
            status: edited_status(compose),
        }
    } else {
        BreakDecision {
            drop: false,
            headers: None,
            body: None,
            status: None,
        }
    };
    if compose.composing.get()
        && compose
            .paused_id
            .get()
            .is_some_and(|pid| current_paused.is_some_and(|(id, _)| id == pid))
    {
        reset_compose(compose);
    }
    if !controls.hub.resolve_break(decision) {
        set_status(controls, StatusMsg::BreakDone);
    }
}
