//! Rules tab: grouped rule toggles, quick-insert examples, and pure-Rust rule editor.
//!
//! No QuickJS runtime or desktop breakpoint pause queue is included on mobile (ADR-0003 §3.1).
//!
//! ## Motion Inventory
//! - Rule group toggles: native-style switch thumb spring / instant reduce-motion transition.
//! - Quick-insert & Save-as-Group chips: `MOTION_PRESS_MS` ease-out press tint + `PRESS_SCALE`.

use nsh_base::button;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_core::rule_templates::MOBILE_QUICK_RULE_TEMPLATES;
use zniff_core::rules;
use zniff_ui::a11y::apply_focus_ring;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ControlSize, MOTION_PRESS_MS, RowTone, RowTrailing, TypeRole, apply_type_role,
    control_height_px, motion_ms, touch_hit_slop, ui_action_row, ui_cell_text_input_sized, ui_col,
    ui_group_section_with_action, ui_group_text, ui_icon_chip, ui_inset_group, ui_row,
    ui_row_between, ui_tappable_switch_row,
};
use zniff_ui::theme::{accent_blue_text, fg_muted, status_err_fg, status_ok_fg};

use crate::rule_group_sheet::{rule_examples_sheet_overlay, rule_group_sheet_overlay};
use crate::state::MobileAppState;
use crate::state_tls_bypass::tls_bypass_scope_status;
use crate::ui_helpers::{desktop_bridge_guidance_section, mobile_tab_scroll_body};

/// Pure-Rust rules workspace (`Rule Groups`, horizontal `Quick Insert`, `Rules` editor + sheets).
pub fn rules_tab_view(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let split_state = state.clone();

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(mobile_tab_scroll_body(
            move || split_state.is_tablet_split(),
            ui_col()
                .w_full()
                .gap_6()
                .pt_2()
                .child(rule_groups_section(state.clone(), langs))
                .child(tls_scope_quick_section(state.clone(), langs))
                .child(desktop_bridge_guidance_section(
                    state.clone(),
                    "rules-bridge-open-sync",
                    false,
                ))
                .child(quick_insert_section(state.clone()))
                .child(rule_editor_section(state.clone(), langs)),
        ))
        .child(rule_group_sheet_overlay(state.clone()))
        .child(rule_examples_sheet_overlay(state))
}

fn tls_scope_quick_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let only_sig = state.bypass_mode_only;
    let hosts_sig = state.bypass_hosts_text;
    let pin_sig = state.system_pinning_bypass;
    let open_st = state;

    zniff_ui::kit::ui_group_section(
        None,
        None,
        ui_inset_group(vec![
            ui_action_row(
                tr("TLS 解密范围", "TLS Decryption Scope"),
                RowTone::Default,
                Some(Glyph::Shield),
                RowTrailing::Value(
                    (move || {
                        SharedString::from(tls_bypass_scope_status(
                            only_sig.get(),
                            &hosts_sig.get(),
                            pin_sig.get(),
                            ui_lang(langs),
                        ))
                    })
                    .into_reactive(),
                ),
            )
            .test_id("rules-tls-bypass-open")
            .on_press(move || open_st.open_tls_bypass_sheet())
            .into_element(),
        ]),
    )
}

fn section_header_action(
    test_id: &'static str,
    leading: Option<Glyph>,
    label: impl IntoReactive<SharedString>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let mut btn = button()
        .test_id(test_id)
        .h(move || control_height_px(ControlSize::Xs))
        .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
        .px_2()
        .gap_1()
        .rounded_full()
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.opacity(0.55_f32)
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_opacity()
        .duration(move || motion_ms(MOTION_PRESS_MS))
        .focus_visible(apply_focus_ring)
        .on_press(on_press);
    if let Some(glyph_kind) = leading {
        btn = btn.child(glyph_px(
            12.0,
            move || glyph_kind,
            || color(accent_blue_text()),
        ));
    }
    btn.child(
        apply_type_role(text(label), TypeRole::Caption)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(accent_blue_text()),
    )
}

fn rule_groups_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let groups_sig = state.rule_groups;
    let new_state = state.clone();
    let list_state = state;
    let meta_sig = computed(move || {
        groups_sig.with(|gs| {
            gs.iter()
                .map(|g| (g.name.clone(), g.rules.clone()))
                .collect::<Vec<_>>()
        })
    });

    let new_btn = section_header_action(
        "rules-new-group-btn",
        Some(Glyph::Plus),
        tr("新建", "New"),
        move || new_state.open_new_rule_group(),
    );

    let footer = ui_group_text(tr(
        "拨动开关即时启停分组；点击分组名称可编辑或删除。",
        "Toggle switches to enable or disable groups; tap a group name to edit or delete.",
    ));

    ui_group_section_with_action(
        tr("规则分组", "Rule Groups"),
        new_btn,
        footer,
        dynamic(move || {
            let meta = meta_sig.get();
            if meta.is_empty() {
                let empty_st = list_state.clone();
                return ui_inset_group(vec![
                    ui_action_row(
                        tr("新建规则分组…", "New Rule Group…"),
                        RowTone::Accent,
                        Some(Glyph::Plus),
                        RowTrailing::None,
                    )
                    .on_press(move || empty_st.open_new_rule_group())
                    .into_element(),
                ])
                .into_element();
            }
            let rows = meta
                .into_iter()
                .enumerate()
                .map(|(idx, (raw_name, raw_rules))| {
                    let st_open = list_state.clone();
                    let st_toggle = list_state.clone();
                    let name_for_title = raw_name.clone();
                    let name_for_open = raw_name;
                    ui_tappable_switch_row(
                        move || {
                            let title = match (name_for_title.as_str(), ui_lang(langs)) {
                                ("CORS Headers", Lang::Zh) => "跨域响应头",
                                ("No Cache", Lang::Zh) => "禁用缓存",
                                _ => name_for_title.as_str(),
                            };
                            SharedString::from(title.to_string())
                        },
                        raw_rules,
                        true,
                        move || groups_sig.with(|gs| gs.get(idx).is_some_and(|g| g.enabled)),
                        move || st_open.open_edit_rule_group(&name_for_open),
                        move |next| st_toggle.toggle_rule_group_at(idx, next),
                    )
                    .into_element()
                })
                .collect();
            ui_inset_group(rows).into_element()
        }),
    )
}

fn quick_insert_section(state: MobileAppState) -> impl IntoElement {
    let browse_state = state.clone();
    let browse_btn = section_header_action(
        "rules-browse-examples",
        None,
        tr("全部示例…", "All Examples…"),
        move || browse_state.rule_group_sheet.examples_open.set(true),
    );

    let add_snippet = move |tpl: zniff_core::rule_templates::RuleTemplate| {
        let s = state.clone();
        ui_icon_chip(Glyph::Plus, tr(tpl.label_zh, tpl.label_en), move || {
            s.append_rule_snippet(tpl.rule_line);
        })
        .accessibility_label(tr_opt(tpl.label_zh, tpl.label_en))
        .accessibility_hint(Some(SharedString::from(tpl.rule_line)))
    };

    ui_group_section_with_action(
        tr("快捷插入", "Quick Insert"),
        browse_btn,
        None,
        ui_inset_group(vec![
            scroll()
                .horizontal()
                .w_full()
                .child(
                    view()
                        .flex_row()
                        .px_4()
                        .py_2p5()
                        .gap_2()
                        .items_center()
                        .children(MOBILE_QUICK_RULE_TEMPLATES.iter().copied().map(add_snippet)),
                )
                .into_element(),
        ]),
    )
}

pub(crate) fn rule_status_copy(
    txt: &str,
    invalid: &[usize],
    lang: Lang,
) -> (SharedString, AdaptiveColor) {
    if txt.trim().is_empty() {
        return (
            SharedString::from(t(lang, "每行一条规则", "One rule per line")),
            fg_muted(),
        );
    }
    if !invalid.is_empty() {
        let shown: Vec<String> = invalid.iter().take(5).map(ToString::to_string).collect();
        let ellipsis = if invalid.len() > 5 { "…" } else { "" };
        let msg = match lang {
            Lang::Zh => format!("第 {}{} 行无法识别", shown.join("、"), ellipsis),
            Lang::En => {
                if invalid.len() == 1 {
                    format!("Line {} not recognized", shown[0])
                } else {
                    format!("Lines {}{} not recognized", shown.join(", "), ellipsis)
                }
            }
        };
        return (SharedString::from(msg), status_err_fg());
    }
    let count = rules::parse_rules(txt).len();
    let msg = match lang {
        Lang::Zh => format!("✓ {count} 条规则"),
        Lang::En => {
            if count == 1 {
                "✓ 1 rule".to_string()
            } else {
                format!("✓ {count} rules")
            }
        }
    };
    (SharedString::from(msg), status_ok_fg())
}

fn rule_editor_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let ed_state = state.clone();
    let status_state = state.clone();
    let color_state = state.clone();
    let save_check = state.clone();
    let save_press = state;
    let dirty = status_state.rules_dirty;
    let invalid_lines = computed(move || {
        ed_state
            .rules_text
            .with(|txt| rules::invalid_rule_lines(txt))
    });

    let editor_cell = ui_cell_text_input_sized(
        move || ed_state.rules_text.get(),
        tr("规则", "Rules"),
        "cors *.vicanso.dev\ndelay api.vicanso.dev 500ms",
        220.0,
        true,
        move |next| ed_state.set_rules_draft_text(next.to_string()),
    )
    .h(move || px((window().height.0 * 0.32).max(200.0)))
    .auto_correct(false)
    .auto_capitalize(AutoCapitalize::None)
    .text_size(move || scaled_px(14.0))
    .line_height(move || scaled_px(20.0))
    .style_with(|s| {
        s.font_family(move || {
            nsh_base::theme()
                .font_mono
                .clone()
                .unwrap_or_else(|| "Menlo".into())
        })
    });

    let save_group_btn = when(
        move || !save_check.rules_text.with(|txt| txt.trim().is_empty()),
        move || {
            let st = save_press.clone();
            ui_icon_chip(
                Glyph::Plus,
                tr("存为分组…", "Save as Group…"),
                move || {
                    st.open_save_workspace_as_group();
                },
            )
            .test_id("rules-save-group-btn")
        },
    );

    let status_row = ui_row_between()
        .w_full()
        .items_center()
        .gap_2()
        .px_4()
        .py_2p5()
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .flex_wrap()
                .items_center()
                .child(
                    apply_type_role(
                        text(move || {
                            let lang = ui_lang(langs);
                            status_state.rules_text.with(|txt| {
                                invalid_lines.with(|bad| rule_status_copy(txt, bad, lang).0)
                            })
                        }),
                        TypeRole::Caption,
                    )
                    .text_color(move || {
                        color_state.rules_text.with(|txt| {
                            invalid_lines.with(|bad| rule_status_copy(txt, bad, Lang::En).1)
                        })
                    }),
                )
                .child(when(
                    move || dirty.get(),
                    move || {
                        apply_type_role(text(tr(" · 未应用", " · Not applied")), TypeRole::Caption)
                            .text_color(fg_muted())
                    },
                )),
        )
        .child(save_group_btn);

    let footer = tr(
        "支持 map-remote、map-local 状态码、replace、json、header、query、delay、throttle、block、cors、resolve；改完点右上角「应用」，或存为上方规则分组随时开关复用。",
        "Supports map-remote, map-local status, replace, json, header, query, delay, throttle, block, cors, and resolve. Tap Apply above or Save as Group to toggle presets anytime.",
    );

    zniff_ui::kit::ui_group_section(
        ui_group_text(tr("规则", "Rules")),
        ui_group_text(footer),
        ui_inset_group(vec![editor_cell.into_element(), status_row.into_element()]),
    )
}
