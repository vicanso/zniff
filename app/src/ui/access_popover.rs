#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct AccessControlProps {
    pub(crate) open: Signal<bool>,
    pub(crate) proxy_auth: Signal<String>,
    pub(crate) allow_hosts: Signal<String>,
    pub(crate) allow_hosts_strict: Signal<bool>,
    pub(crate) allow_hosts_locked: Signal<bool>,
    pub(crate) allow_denied: Signal<allow_hosts::AllowDeniedSummary>,
    pub(crate) controls: Arc<Controls>,
}

/// Evaluates whether Basic auth is active and how host restrictions affect proxied requests.
pub(crate) fn access_summary_state(
    proxy_auth: &str,
    allow_hosts: &str,
    strict: bool,
) -> (bool, bool, bool) {
    let auth_active = !proxy_auth.trim().is_empty();
    let rules = crate::allow_hosts::AllowHostRules::parse(allow_hosts, strict);
    (auth_active, rules.denies_all(), rules.is_restricted())
}

/// Combined footer popover for machine-level proxy authentication and allowed host rules.
pub(crate) fn access_control_popover(props: AccessControlProps) -> impl IntoElement {
    let open = props.open;
    let (controls, denied_controls, allow_hosts) = (
        props.controls.clone(),
        props.controls.clone(),
        props.allow_hosts,
    );
    ui_popover(open, Placement::Top, Align::End)
        .trigger(access_trigger_pill(open, &props))
        .child(
            view()
                .w(px(340.0))
                .p_3()
                .gap_2p5()
                .child(proxy_auth_section(props.proxy_auth, controls.clone()))
                .child(ui_divider())
                .child(allow_hosts_section(
                    allow_hosts,
                    props.allow_hosts_strict,
                    props.allow_hosts_locked,
                    Rc::new(move |raw: &str| apply_allow_hosts_change(&controls, allow_hosts, raw)),
                ))
                .child(allow_denied_summary_section(
                    props.allow_denied,
                    allow_hosts,
                    props.allow_hosts_locked,
                    denied_controls,
                )),
        )
}

fn access_trigger_label(lang: Lang, blocked: u64, denies_all: bool) -> SharedString {
    if blocked > 0 {
        let count = present::format_thousands(blocked);
        match lang {
            Lang::Zh => format!("安全 · 拦截 {count}").into(),
            Lang::En => format!("Access · {count} denied").into(),
        }
    } else if denies_all {
        t(lang, "安全 · 全拒", "Access · Denied").into()
    } else {
        t(lang, "安全", "Access").into()
    }
}

/// Footer trigger pill showing live authentication, host-restriction, and strict deny-all state.
pub(crate) fn access_trigger_pill(
    open: Signal<bool>,
    props: &AccessControlProps,
) -> impl IntoElement {
    let langs = ui_langs();
    let (proxy_auth, allow_hosts, allow_hosts_strict, allow_denied) = (
        props.proxy_auth,
        props.allow_hosts,
        props.allow_hosts_strict,
        props.allow_denied,
    );
    let state = move || {
        access_summary_state(
            &proxy_auth.get(),
            &allow_hosts.get(),
            allow_hosts_strict.get(),
        )
    };
    let denied_total = move || allow_denied.with(|summary| summary.total);
    let is_warn = move || state().1 || denied_total() > 0;
    let is_active = move || {
        let (auth_on, _, restricted) = state();
        open.get() || auth_on || restricted
    };

    footer_warn_trigger_pill(is_warn, is_active)
        .child(ui_status_dot(move || {
            let (auth_on, denies_all, restricted) = state();
            if denies_all || denied_total() > 0 {
                status_warn_fg()
            } else if auth_on || restricted {
                status_ok_fg()
            } else {
                fg_muted()
            }
        }))
        .child(
            text(move || access_trigger_label(ui_lang(langs), denied_total(), state().1))
                .tabular_nums()
                .number_of_lines(1)
                .text_size(px(TEXT_XS))
                .text_color(move || {
                    if is_warn() {
                        status_warn_fg()
                    } else if is_active() {
                        accent_blue_text()
                    } else {
                        fg_secondary()
                    }
                }),
        )
}

/// Validates `user:pass` format (`empty` disables auth; non-empty requires `:` with non-empty parts or user).
pub(crate) fn is_valid_proxy_auth_draft(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty()
        || trimmed
            .split_once(':')
            .is_some_and(|(user, pass)| !user.is_empty() && !pass.is_empty())
}

pub(crate) fn sync_draft_from_source(source: Signal<String>, draft: Signal<String>) {
    let last_synced = RefCell::new(source.get_untracked());
    effect(move || {
        let cur = source.get();
        let mut prev = last_synced.borrow_mut();
        if *prev != cur {
            *prev = cur.clone();
            untracked(|| draft.set(cur));
        }
    });
}

fn section_header_with_status(
    title_zh: &'static str,
    title_en: &'static str,
    trailing: impl IntoElement,
) -> View {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_1p5()
        .child(
            text(tr(title_zh, title_en))
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg_primary()),
        )
        .child(trailing)
}

fn proxy_auth_input_row(
    draft: Signal<String>,
    show_secret: Signal<bool>,
    is_invalid: impl Fn() -> bool + Copy + 'static,
    proxy_auth: Signal<String>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap_1p5()
        .child(
            ui_validated_input(
                move || draft.get(),
                tr("代理认证凭据", "Proxy auth credentials"),
                tr("user:pass，空着不校验", "user:pass, empty disables auth"),
                is_invalid,
                move || !show_secret.get(),
                move |text| draft.set(text.to_string()),
            )
            .flex_1()
            .min_w(px(0.0))
            .px_2()
            .on_submit(move |text: &str| {
                draft.set(text.to_string());
                if is_valid_proxy_auth_draft(text) {
                    apply_proxy_auth_change(&controls, proxy_auth, text);
                }
            }),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .on_press(move || show_secret.update(|v| *v = !*v))
                .child(
                    text(move || -> SharedString {
                        let (zh, en) = if show_secret.get() {
                            ("隐藏", "Hide")
                        } else {
                            ("显示", "Show")
                        };
                        t(ui_lang(langs), zh, en).into()
                    })
                    .text_size(px(TEXT_XS))
                    .text_color(fg_secondary()),
                ),
        )
}

pub(crate) fn proxy_auth_section(
    proxy_auth: Signal<String>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let langs = ui_langs();
    let active = move || !proxy_auth.get().trim().is_empty();
    let draft = signal(proxy_auth.get_untracked());
    sync_draft_from_source(proxy_auth, draft);
    let show_secret = signal(false);
    let is_dirty = move || draft.get().trim() != proxy_auth.get().trim();
    let is_valid = move || is_valid_proxy_auth_draft(&draft.get());
    let is_invalid = move || !is_valid();
    let (apply_controls, submit_controls, clear_controls) =
        (controls.clone(), controls.clone(), controls);

    view()
        .w_full()
        .gap_1p5()
        .child(section_header_with_status(
            "代理认证",
            "Proxy auth",
            text(move || -> SharedString {
                let (zh, en) = if active() {
                    ("已开启", "Enabled")
                } else {
                    ("未开启", "Off")
                };
                t(ui_lang(langs), zh, en).into()
            })
            .text_size(px(11.0))
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(move || if active() { status_ok_fg() } else { fg_muted() }),
        ))
        .child(
            text(tr(
                "格式为 user:pass，留空表示不校验（同时用于 HTTP Basic 与 SOCKS5 认证，/zniff 安装页豁免）。",
                "Format: user:pass for HTTP Basic & SOCKS5 auth. Empty disables (/zniff is exempt).",
            ))
            .text_size(px(TEXT_XS))
            .line_height(Points(17.0))
            .text_color(fg_muted()),
        )
        .child(proxy_auth_input_row(
            draft,
            show_secret,
            is_invalid,
            proxy_auth,
            submit_controls,
        ))
        .child(when(is_invalid, move || {
            text(tr("格式应为 user:pass", "Use user:pass format"))
                .text_size(px(TEXT_XS))
                .text_color(status_err_fg())
        }))
        .child(draft_action_bar(
            is_dirty,
            is_valid,
            move || !proxy_auth.get().is_empty(),
            ("取消", "Reset"),
            move || draft.set(proxy_auth.get_untracked()),
            move || {
                let next = draft.get_untracked();
                if is_valid_proxy_auth_draft(&next) {
                    apply_proxy_auth_change(&apply_controls, proxy_auth, &next);
                }
            },
            move || {
                draft.set(String::new());
                apply_proxy_auth_change(&clear_controls, proxy_auth, "");
            },
        ))
}

pub(crate) fn draft_action_bar(
    is_dirty: impl Fn() -> bool + Copy + 'static,
    can_apply: impl Fn() -> bool + Copy + 'static,
    has_saved: impl Fn() -> bool + Copy + 'static,
    reset_label: (&'static str, &'static str),
    on_reset: impl Fn() + Clone + 'static,
    on_apply: impl Fn() + Clone + 'static,
    on_clear: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    when(
        move || is_dirty() || has_saved(),
        move || {
            let (on_clear, on_reset, on_apply) =
                (on_clear.clone(), on_reset.clone(), on_apply.clone());
            view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_end()
                .gap_1p5()
                .child(when(is_dirty, move || {
                    let (on_reset, on_apply) = (on_reset.clone(), on_apply.clone());
                    view()
                        .flex_row()
                        .items_center()
                        .gap_1p5()
                        .child(
                            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                                .on_press(on_reset)
                                .child(
                                    compact_control_text(tr(reset_label.0, reset_label.1), TEXT_XS)
                                        .text_color(fg_secondary()),
                                ),
                        )
                        .child(
                            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                                .disabled(move || !can_apply())
                                .on_press(on_apply)
                                .child(
                                    compact_control_text(tr("应用", "Apply"), TEXT_XS)
                                        .text_color(fg_on_accent()),
                                ),
                        )
                }))
                .child(when(has_saved, move || {
                    ui_timed_confirm_danger_button(
                        ControlSize::Sm,
                        tr("清空", "Clear"),
                        tr("确认清空？", "Confirm?"),
                        on_clear.clone(),
                    )
                }))
        },
    )
}

fn allow_hosts_status_header(
    allow_hosts: Signal<String>,
    strict: Signal<bool>,
    locked: Signal<bool>,
) -> impl IntoElement {
    let langs = ui_langs();
    let rules = move || crate::allow_hosts::AllowHostRules::parse(&allow_hosts.get(), strict.get());
    section_header_with_status(
        "允许代理的域名",
        "Allowed hosts",
        view()
            .flex_row()
            .items_center()
            .gap_1p5()
            .child(when(
                move || locked.get(),
                move || {
                    ui_badge(tr("环境变量锁定", "Locked by env/CLI"), BadgeTone::Neutral)
                        .border_1()
                        .border_color(border_control())
                },
            ))
            .child(
                text(move || -> SharedString {
                    let parsed = rules();
                    let (zh, en) = if parsed.denies_all() {
                        ("已拒绝全部", "All denied")
                    } else if parsed.is_restricted() {
                        ("已限制", "Restricted")
                    } else {
                        ("不限制", "Unrestricted")
                    };
                    t(ui_lang(langs), zh, en).into()
                })
                .text_size(px(TEXT_XS))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || {
                    let parsed = rules();
                    if parsed.denies_all() {
                        status_warn_fg()
                    } else if parsed.is_restricted() {
                        status_ok_fg()
                    } else {
                        fg_muted()
                    }
                }),
            ),
    )
}

fn allow_hosts_locked_box(allow_hosts: Signal<String>) -> impl IntoElement {
    let langs = ui_langs();
    ui_card()
        .p_2()
        .rounded(px(RADIUS_MD))
        .border_color(border_control())
        .bg(bg_code())
        .child(
            mono(move || -> SharedString {
                let raw = allow_hosts.get();
                if raw.trim().is_empty() {
                    t(
                        ui_lang(langs),
                        "（未配置 · 全部拒绝）",
                        "(empty · all denied)",
                    )
                    .into()
                } else {
                    raw.into()
                }
            })
            .text_size(px(TEXT_XS))
            .text_color(fg_secondary()),
        )
}

/// Renders the host allow-list editor or read-only locked view inside the Access popover.
pub(crate) fn allow_hosts_section(
    allow_hosts: Signal<String>,
    strict: Signal<bool>,
    locked: Signal<bool>,
    on_change_hosts: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let denies_all = move || {
        crate::allow_hosts::AllowHostRules::parse(&allow_hosts.get(), strict.get()).denies_all()
    };
    let draft = signal(allow_hosts.get_untracked());
    sync_draft_from_source(allow_hosts, draft);
    let is_dirty = move || draft.get().trim() != allow_hosts.get().trim();
    let (edit_cb, clear_cb) = (on_change_hosts.clone(), on_change_hosts);

    view()
        .w_full()
        .gap_1p5()
        .child(allow_hosts_status_header(allow_hosts, strict, locked))
        .child(when(denies_all, move || {
            ui_banner(
                BadgeTone::Warn,
                ui_banner_text(
                    BadgeTone::Warn,
                    tr(
                        "当前拒绝所有代理域名（返回 403）。请填入允许域名，或填写 * 放行全部。",
                        "Strictly denying all proxied domains (403). Add allowed hosts below, or use * for all.",
                    ),
                ),
            )
            .px_2()
            .py_1p5()
            .border_color(status_warn_fg())
        }))
        .child(
            text(tr(
                "每行或逗号分隔：精确域名、*.子域、* 放行全部、-域名 排除，支持 # 注释。",
                "Line/comma separated: exact host, *.sub, * for all, -host to exclude, # comments.",
            ))
            .text_size(px(TEXT_XS))
            .line_height(Points(17.0))
            .text_color(fg_muted()),
        )
        .child(
            when(move || locked.get(), move || allow_hosts_locked_box(allow_hosts))
                .otherwise(move || {
                    let (edit_cb, clear_cb) = (edit_cb.clone(), clear_cb.clone());
                    view()
                        .w_full()
                        .gap_1p5()
                        .child(
                            ui_text_input_sized(
                                move || draft.get(),
                                tr("允许域名列表", "Allowed hosts"),
                                "api.example.com\n*.staging.example.com",
                                76.0,
                                true,
                                move |text| draft.set(text.to_string()),
                            )
                            .px_2()
                            .py_1p5(),
                        )
                        .child(draft_action_bar(
                            is_dirty,
                            || true,
                            move || !allow_hosts.get().is_empty(),
                            ("还原", "Reset"),
                            move || draft.set(allow_hosts.get_untracked()),
                            move || edit_cb(&draft.get_untracked()),
                            move || {
                                draft.set(String::new());
                                clear_cb("");
                            },
                        ))
                }),
        )
}

fn apply_proxy_auth_change(controls: &Controls, proxy_auth: Signal<String>, raw: &str) {
    proxy_auth.set(raw.to_string());
    let stored = raw.trim().to_string();
    controls.hub.set_proxy_auth(&stored);
    #[cfg(not(target_arch = "wasm32"))]
    sync_transparent_proxy_config(controls);
    if let Err(err) = save_config(|config| config.proxy_auth = stored) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::ProxyAuth,
                err: err.to_string(),
            },
        );
    }
}

pub(crate) fn apply_allow_hosts_change(
    controls: &Controls,
    allow_hosts: Signal<String>,
    raw: &str,
) {
    allow_hosts.set(raw.to_string());
    let stored = raw.trim().to_string();
    if let Err(err) = controls.hub.set_allow_hosts(&stored) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::AllowHosts,
                err,
            },
        );
        return;
    }
    if let Err(err) = save_config(|config| config.allow_hosts = stored) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::AllowHosts,
                err: err.to_string(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_proxy_auth_user_pass_drafts() {
        assert!(is_valid_proxy_auth_draft(""));
        assert!(is_valid_proxy_auth_draft("   "));
        assert!(is_valid_proxy_auth_draft("alice:secret"));
        assert!(!is_valid_proxy_auth_draft("alice"));
        assert!(!is_valid_proxy_auth_draft("alice:"));
        assert!(!is_valid_proxy_auth_draft(":secret"));
    }
}
