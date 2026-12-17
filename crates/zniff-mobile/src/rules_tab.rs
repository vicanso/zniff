//! Rules tab: pure Rust `zniff_core::rules` text editor, named rule groups, and quick templates.
//!
//! No QuickJS runtime or desktop breakpoint pause queue is included on mobile (ADR-0003 §3.1).

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::rule_templates::MOBILE_QUICK_RULE_TEMPLATES;
use zniff_core::rules;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, CodeEditorOpts, ControlSize, RADIUS_MD, ui_button, ui_code_editor,
    ui_col, ui_row, ui_row_between, ui_switch_row, ui_timed_confirm_danger_button, ui_tone_badge,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::{bg_code, border_control, fg_muted, fg_primary, status_err_fg, status_ok_fg};

use crate::state::MobileAppState;
use crate::ui_helpers::{mobile_primary_button, mobile_section_card, mobile_tab_scroll_body};

pub fn rules_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let invalid_lines =
        computed(move || state.rules_text.with(|txt| rules::invalid_rule_lines(txt)));
    let split_state = state.clone();

    mobile_tab_scroll_body(
        move || split_state.is_tablet_split(),
        ui_col()
            .w_full()
            .gap_3()
            .child(rules_header_card(state.clone(), invalid_lines, langs))
            .child(quick_templates_card(state.clone()))
            .child(rule_editor_card(state.clone()))
            .child(rule_groups_card(state)),
    )
}

fn rules_header_card(
    state: MobileAppState,
    invalid_lines: Memo<Vec<usize>>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let apply_state = state.clone();
    let clear_state = state;
    mobile_section_card()
        .child(
            ui_row_between()
                .w_full()
                .gap_2()
                .child(section_title(tr("拦截与改写规则", "Rewrite & Filter Rules")))
                .child(ui_tone_badge(
                    move || {
                        let errs = invalid_lines.with(Vec::len);
                        let lang = ui_lang(langs);
                        if errs == 0 {
                            match lang {
                                Lang::Zh => SharedString::from("语法有效"),
                                Lang::En => SharedString::from("Syntax OK"),
                            }
                        } else {
                            match lang {
                                Lang::Zh => SharedString::from(format!("{errs} 行错误")),
                                Lang::En => SharedString::from(format!("{errs} invalid")),
                            }
                        }
                    },
                    move || {
                        if invalid_lines.with(Vec::is_empty) {
                            BadgeTone::Ok
                        } else {
                            BadgeTone::Err
                        }
                    },
                )),
        )
        .child(
            text(tr(
                "支持纯 Rust 规则引擎（map-remote、status、header、delay、block、cors）；桌面专属 map-local 与断点自动跳过。",
                "Powered by pure Rust rules (map-remote, status, header, delay, block, cors); desktop-only map-local & breakpoints are skipped.",
            ))
            .text_size(move || scaled_px(12.0))
            .text_color(fg_muted()),
        )
        .child(
            ui_row()
                .w_full()
                .gap_2()
                .child(
                    mobile_primary_button(tr("应用到抓包引擎", "Apply Rules"), move || {
                        apply_state.reload_rules_on_vpn();
                    })
                    .flex_1(),
                )
                .child(
                    ui_timed_confirm_danger_button(
                        ControlSize::Xs,
                        tr("清空工作区规则", "Clear Workspace"),
                        tr("再次点击确认清空", "Tap again to confirm"),
                        move || {
                            clear_state.rules_text.set(String::new());
                            clear_state.reload_rules_on_vpn();
                        },
                    )
                    .flex_1(),
                ),
        )
}

fn quick_templates_card(state: MobileAppState) -> impl IntoElement {
    let add_snippet = move |tpl: zniff_core::rule_templates::RuleTemplate| {
        let s = state.clone();
        ui_button(ButtonVariant::Outline, ControlSize::Xs)
            .accessibility_label(tr_opt(tpl.label_zh, tpl.label_en))
            .on_press(move || {
                s.rules_text.update(|txt| {
                    if !txt.trim_end().is_empty() {
                        txt.push('\n');
                    }
                    txt.push_str(tpl.rule_line);
                });
            })
            .child(
                mono(tpl.rule_line)
                    .text_size(move || scaled_px(12.0))
                    .text_color(fg_primary()),
            )
    };

    mobile_section_card()
        .child(section_title(tr("快捷规则模板", "Quick Templates")))
        .child(
            ui_row()
                .flex_wrap()
                .gap_2()
                .children(MOBILE_QUICK_RULE_TEMPLATES.iter().copied().map(add_snippet)),
        )
}

fn rule_editor_card(state: MobileAppState) -> impl IntoElement {
    let ed_state = state;
    let invalid = computed(move || {
        ed_state
            .rules_text
            .with(|txt| !rules::invalid_rule_lines(txt).is_empty())
    });

    mobile_section_card()
        .child(
            ui_row_between()
                .w_full()
                .child(section_title(tr("规则编辑", "Rule Editor")))
                .child(
                    text(move || {
                        if invalid.get() {
                            SharedString::from("!")
                        } else {
                            SharedString::from("✓")
                        }
                    })
                    .text_size(move || scaled_px(12.5))
                    .text_color(move || {
                        if invalid.get() {
                            status_err_fg()
                        } else {
                            status_ok_fg()
                        }
                    }),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(196.0))
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(move || {
                    if invalid.get() {
                        status_err_fg()
                    } else {
                        border_control()
                    }
                })
                .bg(bg_code())
                .overflow_hidden()
                .child(ui_code_editor(
                    move || Some(SharedString::from(ed_state.rules_text.get())),
                    "txt",
                    CodeEditorOpts {
                        read_only: false,
                        line_numbers: true,
                        folding: false,
                        soft_wrap: true,
                        font_size: 13.0,
                        line_height: 19.0,
                    },
                    move |next| ed_state.rules_text.set(next.to_string()),
                )),
        )
        .child(
            text(tr(
                "每行一条规则，例如：header api.vicanso.dev res set X-Debug 1",
                "One rule per line, e.g. header api.vicanso.dev res set X-Debug 1",
            ))
            .text_size(move || scaled_px(11.5))
            .text_color(fg_muted()),
        )
}

fn rule_groups_card(state: MobileAppState) -> impl IntoElement {
    let groups_sig = state.rule_groups;
    let langs = ui_langs();
    mobile_section_card()
        .child(section_title(tr("规则分组开关", "Rule Groups")))
        .child(each(
            move || groups_sig.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(idx, g)| format!("{idx}:{}", g.name),
            move |entry, _| {
                let (idx, initial) = entry.get_untracked();
                let st = state.clone();
                let raw_name = initial.name;
                let raw_rules = initial.rules;
                ui_switch_row(
                    move || {
                        let lang = ui_lang(langs);
                        let title = match (raw_name.as_str(), lang) {
                            ("CORS Headers", Lang::Zh) => "跨域响应头",
                            ("No Cache", Lang::Zh) => "禁用缓存",
                            _ => raw_name.as_str(),
                        };
                        SharedString::from(format!("{title} ({raw_rules})"))
                    },
                    move || groups_sig.with(|gs| gs.get(idx).is_some_and(|g| g.enabled)),
                    move |next| {
                        groups_sig.update(|gs| {
                            if let Some(g) = gs.get_mut(idx) {
                                g.enabled = next;
                            }
                        });
                        st.reload_rules_on_vpn();
                    },
                )
            },
        ))
}
