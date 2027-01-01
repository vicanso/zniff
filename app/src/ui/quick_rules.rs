#[allow(unused_imports)]
use super::*;

const F_PATH: u8 = 1 << 0;
const F_MODE: u8 = 1 << 1;
const F_FROM: u8 = 1 << 2;
const F_TO: u8 = 1 << 3;
const F_VARS: u8 = 1 << 4;

#[rustfmt::skip]
const QUICK_FLAGS: [u8; 19] = [
    F_PATH | F_MODE | F_FROM | F_TO | F_VARS, // 0 Replace
    F_PATH | F_FROM,                          // 1 MapRemote
    F_PATH | F_MODE | F_FROM | F_TO,          // 2 MapLocal
    F_PATH | F_MODE | F_FROM,                 // 3 Delay
    F_PATH | F_FROM | F_TO,                   // 4 Break
    F_PATH | F_FROM | F_TO,                   // 5 BreakRes
    F_PATH | F_MODE | F_FROM | F_TO | F_VARS, // 6 Header
    F_PATH | F_FROM | F_TO | F_VARS,          // 7 Query
    F_PATH,                                   // 8 Cors
    F_PATH | F_FROM | F_TO,                   // 9 Throttle
    F_MODE | F_FROM | F_TO,                   // 10 Cert
    F_PATH | F_MODE | F_FROM | F_TO | F_VARS, // 11 Json
    F_PATH,                                   // 12 NoCache
    F_PATH | F_MODE | F_FROM,                 // 13 Block
    F_FROM | F_TO,                            // 14 Resolve
    F_PATH | F_MODE | F_FROM | F_TO,          // 15 Hook
    F_PATH | F_FROM,                          // 16 Upstream
    F_PATH | F_MODE | F_FROM | F_TO,          // 17 WsReplace
    F_PATH | F_MODE | F_FROM,                 // 18 ReplayHar
];

const QUICK_FROM_PH: [&str; 19] = [
    "",
    "目标地址: https://other.test/v1|Target URL: https://other.test/v1",
    "本地文件或目录路径（或留空仅填状态码）|Local file or directory (or empty for status)",
    "延迟时长: 2000ms 或 2s|Delay duration: 2000ms or 2s",
    "请求头条件（可选）: X-Debug:1|Header cond (optional): X-Debug:1",
    "请求头条件（可选）: X-Debug:1|Header cond (optional): X-Debug:1",
    "请求头名: X-Debug|Header name: X-Debug",
    "参数名: env|Query param: env",
    "",
    "下行速率或预设: 3g / 256kbps|Down rate or preset: 3g / 256kbps",
    "证书链文件（.crt / .pem）|Certificate chain (.crt / .pem)",
    "JSON 路径: /data/enabled 或 items[0].price|JSON path: /data/enabled or items[0].price",
    "",
    "状态码（默认 403）: 403 / 404 / 503|Status (default 403): 403 / 404 / 503",
    "目标 IP 或主机: 127.0.0.1 / ::1|Target IP or host: 127.0.0.1 / ::1",
    "本机回环 URL: http://127.0.0.1:9000/webhook|Loopback URL: http://127.0.0.1:9000/webhook",
    "目标代理或直连: http://127.0.0.1:8888 / socks5h://... / direct|Target proxy or direct: http://127.0.0.1:8888 / socks5h://... / direct",
    "",
    "HAR 会话文件路径: /path/to/session.har|HAR session file path: /path/to/session.har",
];

const QUICK_TO_PH: [&str; 19] = [
    "",
    "",
    "状态码: 200（可选）|Status: 200 (optional)",
    "",
    "正文子串（可选）: error|Body substr (optional): error",
    "正文子串（可选）: error|Body substr (optional): error",
    "请求头值（留空删除）|Value (empty to delete)",
    "参数值（留空删除）|Value (empty to delete)",
    "",
    "上行速率（可选）: 64kbps|Up rate (optional): 64kbps",
    "私钥文件（.key，合并 PEM 可留空）|Private key (.key, optional if combined)",
    "JSON 值: true / 42 / \"text\"（留空删除）|JSON value: true / 42 / \"text\" (empty to delete)",
    "",
    "",
    "端口（可选）: 8080|Port (optional): 8080",
    "方向/超时（可选）: both / 3000ms|Phase/timeout (optional): both / 3000ms",
    "",
    "",
    "",
];

const QUICK_ERRS: [&str; 19] = [
    "",
    "请输入以 http:// 或 https:// 开头的目标 URL|Enter a target URL starting with http:// or https://",
    "请填写本地文件路径，或填写有效状态码（100-599）|Provide a local file path or valid status code (100-599)",
    "请输入合法延迟时长（如 500ms 或 2s）|Enter a valid delay duration (e.g. 500ms or 2s)",
    "",
    "",
    "",
    "",
    "",
    "请输入速率或预设（如 3g、slow-3g、256kbps）|Enter a bandwidth rate or preset (e.g. 3g or 256kbps)",
    "请填写或选择证书文件（.crt / .pem）|Select or enter a certificate file (.crt / .pem)",
    "",
    "",
    "",
    "请输入合法目标 IP/主机名，且域名不能含路径或端口|Enter a valid target IP/host (source host without path/port)",
    "请输入本机回环 Webhook URL（http://127.0.0.1 或 ::1）|Enter a local loopback Webhook URL (http://127.0.0.1 or ::1)",
    "请输入 direct 或以 http:// / https:// / ntlm:// / socks5:// / socks5h:// 开头的上游地址|Enter direct or a URL starting with http://, https://, ntlm://, socks5://, or socks5h://",
    "",
    "请填写或选择 .har 会话文件路径|Select or enter a .har session file path",
];

fn kind_has(kind: u8, flag: u8) -> bool {
    QUICK_FLAGS[(kind % 19) as usize] & flag != 0
}

fn show_from_input(kind: u8, status_drop: bool) -> bool {
    kind_has(kind, F_FROM) && !(kind % 19 == 13 && status_drop)
}

fn kind_pair(
    table: &[&'static str; 19],
    kind: u8,
    def_zh: &'static str,
    def_en: &'static str,
    lang: Lang,
) -> &'static str {
    let (zh, en) = table[(kind % 19) as usize]
        .split_once('|')
        .unwrap_or((def_zh, def_en));
    t(lang, zh, en)
}

pub(crate) fn config_set(
    bypass: Signal<String>,
    rules: Signal<String>,
    upstream: Signal<String>,
) -> bool {
    !bypass.get().trim().is_empty()
        || !rules.get().trim().is_empty()
        || !upstream.get().trim().is_empty()
}

pub(crate) fn capture_muted(rules_on: Signal<bool>, breaks_on: Signal<bool>) -> bool {
    !rules_on.get() || !breaks_on.get()
}

pub(crate) fn enable_switch(
    on: Signal<bool>,
    zh: &'static str,
    en: &'static str,
    apply: impl Fn(bool) + 'static,
) -> impl IntoElement {
    ui_switch_row(
        tr(zh, en),
        move || on.get(),
        move |next| {
            on.set(next);
            apply(next);
        },
    )
}

/// Compact pill-track toggle switch for rules panel headers and inline toggles.
pub(crate) fn mini_toggle_switch(
    on: Signal<bool>,
    zh: &'static str,
    en: &'static str,
    apply: impl Fn(bool) + 'static,
) -> impl IntoElement {
    ui_compact_switch(
        move || on.get(),
        tr_opt(zh, en),
        move |next| {
            on.set(next);
            apply(next);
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
        ui_xs(tr(zh, en))
            .number_of_lines(1)
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || ui_pick(on.get(), fg_primary(), fg_muted())),
    )
}

pub(crate) fn rules_panel_editor_height(window_h: f32, quick_add_open: bool) -> f32 {
    if window_h.is_finite() && window_h > 0.0 {
        let (ratio, min_h, max_h) = if quick_add_open {
            (0.20, 96.0, 176.0)
        } else {
            (0.28, 120.0, 240.0)
        };
        (window_h * ratio).round().clamp(min_h, max_h)
    } else {
        140.0
    }
}

pub(crate) fn rules_editor(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    quick_add_open: Signal<bool>,
) -> impl IntoElement {
    guard_culled_pointer_events(view())
        .w_full()
        .h(move || {
            px(rules_panel_editor_height(
                window().height.0,
                quick_add_open.get(),
            ))
        })
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .overflow_hidden()
        .child(
            editor()
                .value(move || SharedString::from(target.current_text()))
                .language("plaintext")
                .line_numbers(true)
                .folding(false)
                .soft_wrap(true)
                .font_size(move || scaled_px(12.0))
                .line_height(move || scaled_px(18.0))
                .scroll_beyond_last_line(false)
                .placeholder(move || {
                    SharedString::from(tr(
                        "一行一条：break example.com/api",
                        "One rule per line: break example.com/api",
                    )())
                })
                .on_change(move |change: &nsh_base::EditorChange| {
                    target.commit(&controls, change.value.to_string())
                })
                .size_full(),
        )
}

pub(crate) fn quick_side_chip(
    response: Signal<bool>,
    target_res: bool,
    zh: &'static str,
    en: &'static str,
) -> impl IntoElement {
    let active = move || response.get() == target_res;
    button()
        .selected(active)
        .h(px(26.0))
        .px_2()
        .flex_row()
        .items_center()
        .justify_center()
        .border_r(move || px(if !target_res { 1.0 } else { 0.0 }))
        .border_r_color(border_control())
        .bg(move || ui_pick(active(), accent_blue_soft(), bg_control()))
        .hover(|s| s.bg(move || ui_pick(active(), accent_blue_soft_hover(), bg_control_hover())))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .on_press(move |_: &()| response.set(target_res))
        .child(
            ui_xs(tr(zh, en))
                .number_of_lines(1)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(active(), accent_blue_text(), fg_secondary())),
        )
}

pub(crate) fn clear_quick_draft(draft: QuickRuleDraftSignals) {
    draft.editing_line.set(None);
    draft.host.set(String::new());
    draft.path.set(String::new());
    draft.op.set(String::new());
    draft.req_body.set(String::new());
    draft.req_header.set(String::new());
    draft.from.set(String::new());
    draft.to.set(String::new());
    draft.modes.reset();
}

/// Groups rule kinds that share identical `from`/`to` input semantics (`break`/`break-res`).
pub(crate) fn quick_action_input_group(kind: u8) -> u8 {
    match kind % 19 {
        4 | 5 => 4,
        other => other,
    }
}

/// Returns whether switching from `prev_kind` to `next_kind` keeps the same
/// semantics for the two action inputs (`from` and `to`).
pub(crate) fn quick_kind_shares_action_inputs(prev_kind: u8, next_kind: u8) -> bool {
    quick_action_input_group(prev_kind) == quick_action_input_group(next_kind)
}

/// Switches the quick-rule builder to `next_kind`, keeping match target fields
/// (`host`, `path`, `op`) while clearing incompatible action inputs (`from`, `to`)
/// and ending active field editing so native placeholders refresh cleanly.
pub(crate) fn switch_quick_kind(draft: QuickRuleDraftSignals, next_kind: u8) {
    if !quick_kind_shares_action_inputs(draft.kind.get_untracked(), next_kind) {
        dismiss_keyboard();
        draft.from.set(String::new());
        draft.to.set(String::new());
    }
    draft.kind.set(next_kind);
}

pub(crate) fn quick_draft_has_input(draft: QuickRuleDraftSignals) -> bool {
    draft.editing_line.get().is_some()
        || !draft.host.get().trim().is_empty()
        || !draft.path.get().trim().is_empty()
        || !draft.op.get().trim().is_empty()
        || !draft.req_body.get().trim().is_empty()
        || !draft.req_header.get().trim().is_empty()
        || !draft.from.get().trim().is_empty()
        || !draft.to.get().trim().is_empty()
}

#[derive(Clone)]
struct QuickCtx {
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    open: Signal<bool>,
}

impl QuickCtx {
    fn input_slot(
        &self,
        value: Signal<String>,
        placeholder: impl IntoReactive<String> + 'static,
    ) -> View {
        let c = self.clone();
        let field = submit_input(
            value,
            placeholder,
            28.0,
            move |text| value.set(text.to_string()),
            move |_| submit_quick_add(&c),
        );
        view().flex_1().min_w(px(0.0)).child(field)
    }

    fn action_slot(
        &self,
        visible: impl Fn() -> bool + 'static,
        value: Signal<String>,
        placeholder: fn(u8, Lang) -> &'static str,
    ) -> impl IntoElement {
        let (langs, kind, c) = (ui_langs(), self.draft.kind, self.clone());
        each(
            move || {
                if visible() {
                    vec![quick_action_input_group(kind.get())]
                } else {
                    Vec::new()
                }
            },
            |group| *group,
            move |_, _| {
                c.input_slot(value, move || {
                    placeholder(kind.get(), ui_lang(langs)).to_string()
                })
            },
        )
    }
}

fn cond_row_active(draft: QuickRuleDraftSignals, cond_open: Signal<bool>) -> bool {
    let k = draft.kind.get();
    let (req_body, req_header) = (draft.req_body.get(), draft.req_header.get());
    let (eff_b, eff_h) = effective_quick_req_cond(k, &req_body, &req_header);
    (kind_shows_body_cond_chip(k) && cond_open.get())
        || !eff_b.trim().is_empty()
        || !eff_h.trim().is_empty()
}

pub(crate) fn quick_add_section(
    target: RuleEditTarget,
    controls: Arc<Controls>,
    draft: QuickRuleDraftSignals,
    open: Signal<bool>,
) -> impl IntoElement {
    when(
        move || open.get(),
        move || {
            let cond_open = signal(false);
            let ctx = QuickCtx {
                target,
                controls: controls.clone(),
                draft,
                open,
            };
            let cond_c = ctx.clone();
            ui_col()
                .w_full()
                .p_2()
                .gap_1p5()
                .rounded(px(RADIUS_MD))
                .bg(bg_canvas())
                .child(quick_add_header(draft, open))
                .child(quick_add_row_one(&ctx, cond_open))
                .child(when(
                    move || cond_row_active(draft, cond_open),
                    move || quick_add_cond_row(cond_c.clone()),
                ))
                .child(quick_add_row_two(&ctx))
                .child(quick_add_validation_hint(draft))
                .child(quick_add_example_row(draft))
        },
    )
}

fn ghost_xs_btn(
    zh: &'static str,
    en: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
        .px_1p5()
        .on_press(move |_: &()| on_press())
        .child(ui_muted_xs(tr(zh, en)))
}

fn quick_add_header(draft: QuickRuleDraftSignals, open: Signal<bool>) -> impl IntoElement {
    let (langs, editing_line) = (ui_langs(), draft.editing_line);
    ui_row_between()
        .h(px(22.0))
        .gap_1p5()
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .tooltip(label_tip(
                    "折叠表单并保留当前草稿",
                    "Collapse form while keeping current draft",
                ))
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .w_full()
                        .min_w(px(0.0))
                        .px_1()
                        .gap_1()
                        .justify_start()
                        .on_press(move |_: &()| open.set(false))
                        .child(glyph_px(9.5, || Glyph::Chevron, || color(fg_muted())))
                        .child(
                            ui_muted_xs(tr("按类型配置规则", "Configure Rule"))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(when(
                            move || editing_line.get().is_some(),
                            move || {
                                ui_tone_badge(
                                    move || -> SharedString {
                                        let n = editing_line.get().map_or(0, |i| i + 1);
                                        match ui_lang(langs) {
                                            Lang::Zh => format!("编辑第 {n} 行"),
                                            Lang::En => format!("Editing line {n}"),
                                        }
                                        .into()
                                    },
                                    || BadgeTone::Warn,
                                )
                            },
                        )),
                ),
        )
        .child(
            ui_row()
                .flex_shrink_0()
                .gap_1()
                .child(when(
                    move || quick_draft_has_input(draft),
                    move || ghost_xs_btn("清空", "Clear", move || clear_quick_draft(draft)),
                ))
                .child(
                    view()
                        .tooltip(label_tip(
                            "关闭并清空当前草稿",
                            "Close form and discard draft",
                        ))
                        .child(ghost_xs_btn("关闭", "Close", move || {
                            clear_quick_draft(draft);
                            open.set(false);
                        })),
                ),
        )
}

fn quick_add_example_row(draft: QuickRuleDraftSignals) -> impl IntoElement {
    let kind = draft.kind;
    ui_row_between()
        .h(px(ControlSize::Xs.height()))
        .px_0p5()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .child(ui_muted_xs(tr("示例", "Example")).flex_shrink_0())
                .child(
                    ui_mono_xs(move || SharedString::from(quick_rule_example(kind.get())))
                        .flex_1()
                        .min_w(px(0.0))
                        .text_overflow(EllipsizeMode::Tail)
                        .text_color(fg_secondary()),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .tooltip(label_tip(
                    "将当前类型的常用示例填入上方输入框",
                    "Fill fields above with this rule example",
                ))
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .h(move || scaled_px(20.0))
                        .px_1p5()
                        .on_press(move |_: &()| {
                            fill_draft_signals_from_rule_line(
                                quick_rule_example(kind.get_untracked()),
                                draft,
                            );
                        })
                        .child(
                            ui_xs(tr("填入示例", "Use example"))
                                .number_of_lines(1)
                                .font_weight(UI_WEIGHT_MEDIUM)
                                .text_color(accent_blue_text()),
                        ),
                ),
        )
}

fn quick_add_row_one(ctx: &QuickCtx, cond_open: Signal<bool>) -> impl IntoElement {
    let (kind, op_open, draft) = (ctx.draft.kind, signal(false), ctx.draft);
    let show_op = move || {
        quick_kind(kind.get()).supports_graphql_op()
            && (op_open.get() || !draft.op.get().trim().is_empty())
    };
    let (path_c, op_c) = (ctx.clone(), ctx.clone());
    ui_row()
        .gap_1()
        .child(quick_kind_dropdown(draft))
        .child(ctx.input_slot(draft.host, tr("域名（*）", "Host (*)")))
        .child(when(
            move || kind_has(kind.get(), F_PATH),
            move || path_c.input_slot(draft.path, tr("路径（*）", "Path (*)")),
        ))
        .child(when(show_op, move || {
            let c = op_c.clone();
            let field = submit_input(
                draft.op,
                tr("GraphQL 操作名", "GraphQL op"),
                28.0,
                move |text| draft.op.set(text.to_string()),
                move |_| submit_quick_add(&c),
            );
            view()
                .w(px(96.0))
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .child(field)
        }))
        .child(when(
            move || quick_kind(kind.get()).supports_graphql_op() && !show_op(),
            move || {
                view()
                    .flex_shrink_0()
                    .tooltip(label_tip(
                        "附加 GraphQL 操作名条件（op=…）",
                        "Filter by GraphQL operation name (op=…)",
                    ))
                    .child(
                        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                            .h(move || scaled_px(26.0))
                            .px_1p5()
                            .on_press(move |_: &()| op_open.set(true))
                            .child(
                                ui_mono_xs("GQL")
                                    .font_weight(UI_WEIGHT_MEDIUM)
                                    .text_color(fg_muted()),
                            ),
                    )
            },
        ))
        .child(when(
            move || kind_shows_body_cond_chip(kind.get()) && !cond_row_active(draft, cond_open),
            move || {
                view()
                    .flex_shrink_0()
                    .tooltip(label_tip(
                        "附加请求体/请求头匹配条件（body=… / header=…）",
                        "Filter by request body or header (body=… / header=…)",
                    ))
                    .child(
                        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                            .h(move || scaled_px(26.0))
                            .px_1p5()
                            .on_press(move |_: &()| cond_open.set(true))
                            .child(
                                ui_mono_xs("Body")
                                    .font_weight(UI_WEIGHT_MEDIUM)
                                    .text_color(fg_muted()),
                            ),
                    )
            },
        ))
        .child(when(
            move || kind_has(kind.get(), F_MODE),
            move || quick_add_mode_chip(draft),
        ))
}

fn quick_add_cond_row(ctx: QuickCtx) -> impl IntoElement {
    ui_row()
        .gap_1()
        .child(ctx.input_slot(
            ctx.draft.req_body,
            tr(
                "请求体包含（可选）: createOrder",
                "Req body contains (opt): createOrder",
            ),
        ))
        .child(ctx.input_slot(
            ctx.draft.req_header,
            tr(
                "请求头条件（可选）: X-Env:gray",
                "Req header cond (opt): X-Env:gray",
            ),
        ))
}

fn mode_chip_spec(
    modes: QuickRuleModeSignals,
    key: u8,
) -> (
    Signal<bool>,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
) {
    match key {
        2 => (modes.local_fallback, "本地", "Local", "回源", "Fallback"),
        3 => (modes.delay_res, "请求", "Req", "响应", "Res"),
        10 => (modes.mitm_mtls, "MITM", "MITM", "mTLS", "mTLS"),
        13 => (modes.status_drop, "状态码", "Status", "断开", "Drop"),
        18 => (
            modes.replay_fallback,
            "仅回放",
            "Strict 404",
            "回源",
            "Fallback",
        ),
        _ => (modes.req_res, "请求", "Req", "响应", "Res"),
    }
}

fn quick_add_mode_chip(draft: QuickRuleDraftSignals) -> impl IntoElement {
    let (kind, modes) = (draft.kind, draft.modes);
    ui_row()
        .h(px(28.0))
        .flex_shrink_0()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_control())
        .overflow_hidden()
        .child(each(
            move || {
                let k = kind.get() % 19;
                vec![if matches!(k, 2 | 3 | 10 | 13 | 18) {
                    k
                } else {
                    0
                }]
            },
            |k| *k,
            move |k, _| {
                let (sig, l_zh, l_en, r_zh, r_en) = mode_chip_spec(modes, k.get_untracked());
                ui_row()
                    .child(quick_side_chip(sig, false, l_zh, l_en))
                    .child(quick_side_chip(sig, true, r_zh, r_en))
            },
        ))
}

#[cfg(not(target_arch = "wasm32"))]
fn quick_file_picker_button(
    target_input: Signal<String>,
    label: impl Fn() -> String + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Outline, ControlSize::Sm)
        .px_2p5()
        .on_press(move |_: &()| {
            spawn(async move {
                if let DialogOutcome::Picked(path) =
                    pick_file_after_paint(open_files_dialog()).await
                {
                    target_input.set(path.display().to_string());
                }
            });
        })
        .child(
            ui_xs(label)
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg_secondary()),
        )
}

fn quick_add_row_two(ctx: &QuickCtx) -> impl IntoElement {
    let (kind, status_drop) = (ctx.draft.kind, ctx.draft.modes.status_drop);
    let from_ph = |k, lang| {
        kind_pair(
            &QUICK_FROM_PH,
            k,
            "查找原文（from）",
            "Find text (from)",
            lang,
        )
    };
    let to_ph = |k, lang| kind_pair(&QUICK_TO_PH, k, "替换成（to）", "Replace with (to)", lang);
    let row = ui_row().gap_1().child(ctx.action_slot(
        move || show_from_input(kind.get(), status_drop.get()),
        ctx.draft.from,
        from_ph,
    ));
    let row = desktop_child!(
        row,
        when(move || matches!(kind.get(), 2 | 10 | 18), {
            let from = ctx.draft.from;
            move || {
                quick_file_picker_button(from, move || {
                    if kind.get() == 10 {
                        tr("选择证书", "Cert…")()
                    } else if kind.get() == 18 {
                        tr("选择 HAR", "HAR…")()
                    } else {
                        tr("选择文件", "Browse")()
                    }
                })
            }
        })
    );
    let row = row
        .child(ctx.action_slot(move || kind_has(kind.get(), F_TO), ctx.draft.to, to_ph))
        .child(when(move || kind_has(kind.get(), F_VARS), {
            let to = ctx.draft.to;
            move || quick_var_menu(to)
        }));
    let row = desktop_child!(
        row,
        when(move || kind.get() == 10, {
            let to = ctx.draft.to;
            move || quick_file_picker_button(to, tr("选择私钥", "Key…"))
        })
    );
    row.child(quick_add_submit_button(ctx.clone()))
}

fn build_rule_from_draft(
    draft: QuickRuleDraftSignals,
    base: &str,
    tracked: bool,
) -> Option<String> {
    let kind_now = if tracked {
        draft.kind.get()
    } else {
        draft.kind.get_untracked()
    };
    let mode_now = if tracked {
        draft.modes.mode_for(kind_now)
    } else {
        draft.modes.signal_for(kind_now).get_untracked()
    };
    let read = |sig: Signal<String>| {
        if tracked {
            sig.get()
        } else {
            sig.get_untracked()
        }
    };
    let (host, path, op, req_body, req_header, from, to) = (
        read(draft.host),
        read(draft.path),
        read(draft.op),
        read(draft.req_body),
        read(draft.req_header),
        read(draft.from),
        read(draft.to),
    );
    let (eff_from, eff_to) = effective_quick_inputs(kind_now, mode_now, &from, &to);
    let (eff_body, eff_hdr) = effective_quick_req_cond(kind_now, &req_body, &req_header);
    let combined =
        crate::rules::combine_rule_pattern(host.trim(), effective_quick_path(kind_now, &path));
    crate::rules::append_quick_rule_with_cond(
        base,
        quick_kind(kind_now),
        &combined,
        mode_now,
        eff_from,
        eff_to,
        crate::rules::QuickRuleExtra {
            op: effective_quick_op(kind_now, &op),
            req_body: eff_body,
            req_header: eff_hdr,
        },
    )
}

pub(crate) fn quick_add_validation_error(
    draft: QuickRuleDraftSignals,
    lang: Lang,
) -> Option<&'static str> {
    let host_raw = draft.host.get();
    let host = host_raw.trim();
    if host.is_empty() {
        return Some(t(
            lang,
            "请输入域名模式，如 * 或 api.example.com",
            "Enter a host pattern (e.g. * or api.example.com)",
        ));
    }
    if host.contains(char::is_whitespace) {
        return Some(t(
            lang,
            "域名模式不能包含空格",
            "Host pattern cannot contain spaces",
        ));
    }
    let kind_now = draft.kind.get();
    if effective_quick_path(kind_now, &draft.path.get())
        .trim()
        .contains(char::is_whitespace)
    {
        return Some(t(
            lang,
            "路径前缀不能包含空格",
            "Path prefix cannot contain spaces",
        ));
    }
    if build_rule_from_draft(draft, "", true).is_some() {
        return None;
    }
    Some(kind_pair(
        &QUICK_ERRS,
        kind_now,
        "请补全必填字段或检查输入格式",
        "Complete required fields or check syntax",
        lang,
    ))
}

fn quick_add_ready(draft: QuickRuleDraftSignals) -> bool {
    quick_add_validation_error(draft, Lang::En).is_none()
}

fn quick_add_validation_hint(draft: QuickRuleDraftSignals) -> impl IntoElement {
    let langs = ui_langs();
    let show = move || {
        quick_draft_has_input(draft) && quick_add_validation_error(draft, Lang::En).is_some()
    };
    when(show, move || {
        ui_xs(move || {
            SharedString::from(quick_add_validation_error(draft, ui_lang(langs)).unwrap_or(""))
        })
        .px_0p5()
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_color(status_warn_fg())
    })
}

fn submit_quick_add(ctx: &QuickCtx) {
    let current = ctx.target.current_text_untracked();
    let editing = ctx.draft.editing_line.get_untracked();
    let base = if editing.is_some() { "" } else { &current };
    let Some(built) = build_rule_from_draft(ctx.draft, base, false) else {
        return;
    };
    let next = editing.map_or_else(
        || built.clone(),
        |idx| replace_rule_line(&current, idx, &built),
    );
    ctx.target.commit(&ctx.controls, next);
    clear_quick_draft(ctx.draft);
    ctx.open.set(false);
}

fn submit_tooltip_text(draft: QuickRuleDraftSignals, lang: Lang) -> SharedString {
    if let Some(reason) = quick_add_validation_error(draft, lang) {
        reason.into()
    } else if let Some(idx) = draft.editing_line.get() {
        let n = idx + 1;
        match lang {
            Lang::Zh => format!("原地替换第 {n} 行规则（Enter）").into(),
            Lang::En => format!("Replace rule line {n} in place (Enter)").into(),
        }
    } else {
        t(
            lang,
            "添加规则到当前编辑器（Enter）",
            "Add rule to editor (Enter)",
        )
        .into()
    }
}

fn submit_btn_label(editing_line: Signal<Option<usize>>, lang: Lang) -> SharedString {
    if let Some(idx) = editing_line.get() {
        let n = idx + 1;
        match lang {
            Lang::Zh => format!("更新第 {n} 行").into(),
            Lang::En => format!("Update line {n}").into(),
        }
    } else {
        t(lang, "确认添加", "Add").into()
    }
}

fn quick_add_submit_button(ctx: QuickCtx) -> impl IntoElement {
    let (langs, draft) = (ui_langs(), ctx.draft);
    let (kind, status_drop, editing_line) =
        (draft.kind, draft.modes.status_drop, draft.editing_line);
    view()
        .flex_grow(move || {
            ui_pick(
                !show_from_input(kind.get(), status_drop.get()),
                1.0_f32,
                0.0_f32,
            )
        })
        .flex_shrink_0()
        .tooltip(ui_tooltip(move || {
            submit_tooltip_text(draft, ui_lang(langs))
        }))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .w_full()
                .px_3()
                .border_color(move || {
                    ui_pick(
                        quick_add_ready(draft),
                        accent_blue_border(),
                        border_control(),
                    )
                })
                .bg(move || ui_pick(quick_add_ready(draft), accent_blue_soft(), bg_control()))
                .hover(move |s| {
                    s.bg(move || {
                        ui_pick(
                            quick_add_ready(draft),
                            accent_blue_soft_hover(),
                            bg_control(),
                        )
                    })
                })
                .active(move |s| {
                    s.bg(move || ui_pick(quick_add_ready(draft), bg_control_active(), bg_control()))
                })
                .disabled(move || !quick_add_ready(draft))
                .on_press(move |_: &()| submit_quick_add(&ctx))
                .child(
                    text(move || submit_btn_label(editing_line, ui_lang(langs)))
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || {
                            ui_pick(quick_add_ready(draft), accent_blue_text(), fg_muted())
                        }),
                ),
        )
}

pub(crate) fn config_field(
    zh: &'static str,
    en: &'static str,
    field: impl IntoElement,
) -> impl IntoElement {
    ui_col()
        .gap_1()
        .w_full()
        .child(ui_muted_xs(tr(zh, en)).font_weight(FontWeight::SEMIBOLD))
        .child(field)
}
