//! Rules tab: pure Rust `zniff_core::rules` text editor, named rule groups, and quick templates.
//!
//! No QuickJS runtime or desktop breakpoint pause queue is included on mobile (ADR-0003 §3.1).

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::rules;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, ui_lang, ui_langs};
use zniff_ui::kit::{
    BadgeTone, ButtonVariant, CodeEditorOpts, ControlSize, TOUCH_TARGET_MIN_PT, ui_button,
    ui_code_editor, ui_col, ui_row, ui_row_between, ui_switch_row, ui_text_input_sized,
    ui_tone_badge,
};
use zniff_ui::primitives::section_title;
use zniff_ui::theme::{fg_muted, fg_primary, status_err_fg, status_ok_fg};

use crate::state::MobileAppState;
use crate::ui_helpers::{
    mobile_outline_button, mobile_page_scroll_body, mobile_primary_button, mobile_section_card,
};

pub fn rules_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let invalid_lines =
        computed(move || state.rules_text.with(|txt| rules::invalid_rule_lines(txt)));

    mobile_page_scroll_body(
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
                .flex_wrap()
                .gap_2()
                .child(
                    mobile_primary_button(tr("应用到抓包引擎", "Apply Rules"), move || {
                        apply_state.reload_rules_on_vpn();
                    }),
                )
                .child(
                    mobile_outline_button(tr("清空工作区规则", "Clear Workspace"), move || {
                        clear_state.rules_text.set(String::new());
                        clear_state.reload_rules_on_vpn();
                    }),
                ),
        )
}

fn quick_templates_card(state: MobileAppState) -> impl IntoElement {
    let add_snippet = move |snippet: &'static str| {
        let s = state.clone();
        ui_button(ButtonVariant::Outline, ControlSize::Sm)
            .min_h(move || scaled_px(TOUCH_TARGET_MIN_PT))
            .on_press(move || {
                s.rules_text.update(|txt| {
                    if !txt.trim_end().is_empty() {
                        txt.push('\n');
                    }
                    txt.push_str(snippet);
                });
            })
            .child(
                text(snippet)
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
                .child(add_snippet("cors *.vicanso.dev"))
                .child(add_snippet("block ads.vicanso.dev 403"))
                .child(add_snippet("delay api.vicanso.dev 500ms"))
                .child(add_snippet("header api.vicanso.dev res set X-Mobile 1")),
        )
}

fn rule_editor_card(state: MobileAppState) -> impl IntoElement {
    let ed_state = state.clone();
    let fallback_state = state;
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
        .child(view().w_full().h(px(200.0)).child(ui_code_editor(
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
        )))
        .child(ui_text_input_sized(
            move || fallback_state.rules_text.get(),
            tr("快速追加或编辑规则", "Quick rule edit"),
            tr(
                "每行一条规则，例如：header api.vicanso.dev res set X-Debug 1",
                "One rule per line, e.g. header api.vicanso.dev res set X-Debug 1",
            ),
            46.0,
            true,
            move |next| fallback_state.rules_text.set(next.to_string()),
        ))
}

fn rule_groups_card(state: MobileAppState) -> impl IntoElement {
    let groups_sig = state.rule_groups;
    mobile_section_card()
        .child(section_title(tr("规则分组开关", "Rule Groups")))
        .child(each(
            move || groups_sig.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(idx, g)| format!("{idx}:{}", g.name),
            move |entry, _| {
                let (idx, initial) = entry.get_untracked();
                let st = state.clone();
                let label = format!("{} ({})", initial.name, initial.rules);
                ui_switch_row(
                    label,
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
