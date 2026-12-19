//! Rule Group creation/editing sheet and categorized portable All Rule Examples sheet (`nsh_base::sheet`).
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Top bar actions & grouped cells: `MOTION_PRESS_MS` ease-out opacity/highlight feedback.

use nsh_base::{SheetDetent, SheetEvent, button, sheet};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_core::rule_templates::{
    MOBILE_RULE_TEMPLATE_GROUPS, RuleTemplate, mobile_template_by_id,
};
use zniff_core::rules;
use zniff_ui::a11y::apply_focus_ring;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    MOTION_INSTANT_MS, MOTION_PRESS_MS, RADIUS_SHEET_TOUCH, RowTone, RowTrailing, TOUCH_ROW_MIN_PT,
    TypeRole, apply_type_role, bind_escape_while, motion_ms, provide_sheet_surface,
    touch_cell_pressed_bg, touch_keyboard_bottom_pad, touch_sheet_bg, ui_action_row,
    ui_cell_text_input, ui_cell_text_input_sized, ui_col, ui_group_section, ui_group_text,
    ui_inset_group, ui_row_between, ui_switch_row_subtitle, ui_touch_sheet_action,
    ui_touch_sheet_header,
};
use zniff_ui::primitives::uncull_nested_scroll;
use zniff_ui::theme::{accent_blue_text, backdrop_scrim, border_divider, fg_muted, fg_primary};

use crate::header_actions::{confirm_destructive, mobile_sheet_confirm_dialog_host};
use crate::rules_tab::rule_status_copy;
use crate::state::MobileAppState;
use crate::toast_host::mobile_modal_toast_host;

/// Bottom sheet for creating a new Rule Group, saving workspace rules into a group, or editing/deleting an existing group.
pub fn rule_group_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let sheet_sig = state.rule_group_sheet;
    let open = sheet_sig.open;
    let body_state = state.clone();
    let toast_state = state.clone();
    let confirm_state = state;

    bind_escape_while(move || open.get(), When::Auto, move || open.set(false));

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("规则分组", "Rule Group"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整规则分组面板", "Resize rule group sheet"))
        .grabber_style(|s| s.w_full().pt_2().pb_1().items_center().justify_center())
        .grabber_content(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded_full()
                .bg(border_divider()),
        )
        .close_on_swipe(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(dynamic(move || {
            let st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                ui_col()
                    .w_full()
                    .child(rule_group_sheet_top_bar(st.clone()))
                    .child(rule_group_sheet_scroll_body(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
        .child(mobile_sheet_confirm_dialog_host(confirm_state, move || {
            open.get()
        }))
}

fn rule_group_sheet_top_bar(state: MobileAppState) -> impl IntoElement {
    let sheet_sig = state.rule_group_sheet;
    let langs = ui_langs();
    let cancel_state = state.clone();
    let save_state = state;

    let save_disabled = move || {
        sheet_sig.name_draft.with(|n| n.trim().is_empty())
            || sheet_sig.rules_draft.with(|r| r.trim().is_empty())
    };
    let cancel_btn = ui_touch_sheet_action(
        tr("取消", "Cancel"),
        false,
        || false,
        move || {
            cancel_state.close_rule_group_sheet();
        },
    );
    let save_btn = ui_touch_sheet_action(tr("保存", "Save"), true, save_disabled, move || {
        save_state.commit_rule_group_sheet();
    })
    .test_id("rule-group-save");

    let title = move || -> SharedString {
        let lang = ui_lang(langs);
        if sheet_sig.editing_original_name.with(Option::is_some) {
            t(lang, "编辑分组", "Edit Group").into()
        } else if sheet_sig.from_workspace.get() {
            t(lang, "保存分组", "Save Group").into()
        } else {
            t(lang, "新建分组", "New Group").into()
        }
    };

    ui_touch_sheet_header(
        title,
        Some(cancel_btn.into_element()),
        Some(save_btn.into_element()),
    )
}

fn rule_group_sheet_scroll_body(state: MobileAppState) -> impl IntoElement {
    let sheet_sig = state.rule_group_sheet;
    let langs = ui_langs();
    let name_draft = sheet_sig.name_draft;
    let rules_draft = sheet_sig.rules_draft;
    let clear_ws = sheet_sig.clear_workspace_on_save;
    let copy_state = state.clone();
    let delete_state = state;

    let invalid_lines = computed(move || rules_draft.with(|txt| rules::invalid_rule_lines(txt)));

    let name_section = ui_group_section(
        ui_group_text(tr("分组名称", "Group Name")),
        None,
        ui_inset_group(vec![
            ui_cell_text_input(
                move || name_draft.get(),
                tr("分组名称", "Group Name"),
                tr("Staging API / 弱网联调", "Staging API / Slow 3G"),
                move |next| name_draft.set(next.to_string()),
            )
            .auto_correct(false)
            .into_element(),
        ]),
    );

    let rules_input = ui_cell_text_input_sized(
        move || rules_draft.get(),
        tr("规则内容", "Rules"),
        "map-remote api.vicanso.dev/v1 https://staging.vicanso.dev/v1",
        170.0,
        true,
        move |next| rules_draft.set(next.to_string()),
    )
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

    let rules_status = view().w_full().px_4().py_2p5().child(
        apply_type_role(
            text(move || {
                let lang = ui_lang(langs);
                rules_draft.with(|txt| invalid_lines.with(|bad| rule_status_copy(txt, bad, lang).0))
            }),
            TypeRole::Caption,
        )
        .text_color(move || {
            rules_draft.with(|txt| invalid_lines.with(|bad| rule_status_copy(txt, bad, Lang::En).1))
        }),
    );

    let rules_section = ui_group_section(
        ui_group_text(tr("分组规则", "Group Rules")),
        None,
        ui_inset_group(vec![
            rules_input.into_element(),
            rules_status.into_element(),
        ]),
    );

    let move_toggle_section = when(
        move || {
            sheet_sig.from_workspace.get() && sheet_sig.editing_original_name.with(Option::is_none)
        },
        move || {
            ui_inset_group(vec![
                ui_switch_row_subtitle(
                    tr(
                        "启用分组并清空下方临时编辑区",
                        "Enable group & clear scratch editor",
                    ),
                    tr(
                        "避免同一批规则在分组与工作区重复执行",
                        "Prevents running the same rules twice in group and editor",
                    ),
                    false,
                    move || clear_ws.get(),
                    move |next| clear_ws.set(next),
                )
                .into_element(),
            ])
        },
    );

    let edit_actions_section = when(
        move || sheet_sig.editing_original_name.with(Option::is_some),
        move || {
            let cp_st = copy_state.clone();
            let del_st = delete_state.clone();
            ui_inset_group(vec![
                ui_action_row(
                    tr("载入副本到下方编辑区", "Copy to Workspace Editor"),
                    RowTone::Accent,
                    Some(Glyph::Copy),
                    RowTrailing::None,
                )
                .on_press(move || cp_st.copy_editing_group_to_workspace())
                .into_element(),
                ui_action_row(
                    tr("删除此分组…", "Delete Group…"),
                    RowTone::Destructive,
                    Some(Glyph::Trash),
                    RowTrailing::None,
                )
                .on_press(move || {
                    let Some(orig) = sheet_sig.editing_original_name.get_untracked() else {
                        return;
                    };
                    let st = del_st.clone();
                    let lang = ui_lang(langs);
                    let title = match lang {
                        Lang::Zh => format!("删除规则分组「{orig}」？"),
                        Lang::En => format!("Delete group \"{orig}\"?"),
                    };
                    let target_name = orig.clone();
                    confirm_destructive(
                        &del_st,
                        title,
                        t(
                            lang,
                            "删除后该分组规则将停止生效。",
                            "Rules in this group will stop applying immediately.",
                        ),
                        t(lang, "删除", "Delete"),
                        move || st.delete_rule_group(&target_name),
                    );
                })
                .into_element(),
            ])
        },
    );

    scroll()
        .w_full()
        .max_h(move || px((window().height.0 * 0.78).max(260.0)))
        .child(uncull_nested_scroll(
            ui_col()
                .w_full()
                .px_4()
                .pt_2()
                .pb(move || touch_keyboard_bottom_pad(24.0))
                .gap_5()
                .child(name_section)
                .child(rules_section)
                .child(move_toggle_section)
                .child(edit_actions_section),
        ))
}

/// Categorized bottom sheet browsing all 13 portable mobile rule examples.
pub fn rule_examples_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.rule_group_sheet.examples_open;
    let body_state = state.clone();
    let toast_state = state;

    bind_escape_while(move || open.get(), When::Always, move || open.set(false));

    sheet()
        .open(move || Some(open.get()))
        .side(Placement::Bottom)
        .detents(vec![SheetDetent::Large])
        .auto_focus(false)
        .accessibility_label(tr_opt("全部规则示例", "All Rule Examples"))
        .backdrop_style(|s| s.bg(backdrop_scrim()))
        .popup_style(|s| {
            s.flex_col()
                .rounded_t(px(RADIUS_SHEET_TOUCH))
                .bg(touch_sheet_bg())
                .overflow_hidden()
        })
        .grabber(true)
        .grabber_accessibility_label(tr_opt("调整规则示例面板", "Resize rule examples sheet"))
        .grabber_style(|s| s.w_full().pt_2().pb_1().items_center().justify_center())
        .grabber_content(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded_full()
                .bg(border_divider()),
        )
        .close_on_swipe(true)
        .close_on_backdrop_press(true)
        .on_open_change(move |ev: &SheetEvent| {
            if let SheetEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .child(dynamic(move || {
            let st = body_state.clone();
            untracked(move || {
                provide_sheet_surface();
                let close_open = open;
                let done_btn = ui_touch_sheet_action(
                    tr("完成", "Done"),
                    true,
                    || false,
                    move || {
                        close_open.set(false);
                    },
                );
                ui_col()
                    .w_full()
                    .child(ui_touch_sheet_header(
                        tr("全部规则示例", "All Rule Examples"),
                        None,
                        Some(done_btn.into_element()),
                    ))
                    .child(rule_examples_scroll_body(st))
                    .into_element()
            })
        }))
        .child(mobile_modal_toast_host(toast_state, move || open.get()))
}

fn rule_examples_scroll_body(state: MobileAppState) -> impl IntoElement {
    let mut sections = ui_col()
        .w_full()
        .px_4()
        .pt_2()
        .pb(move || touch_keyboard_bottom_pad(24.0))
        .gap_5();

    for group in MOBILE_RULE_TEMPLATE_GROUPS {
        let rows: Vec<AnyElement> = group
            .template_ids
            .iter()
            .filter_map(|id| mobile_template_by_id(id))
            .map(|tpl| example_template_row(state.clone(), tpl))
            .collect();
        sections = sections.child(ui_group_section(
            ui_group_text(tr(group.title_zh, group.title_en)),
            None,
            ui_inset_group(rows),
        ));
    }

    let desktop_note = apply_type_role(
        text(tr(
            "说明：涉及宿主文件路径的 map-local / cert / proto、回环 Webhook、桌面阻塞断点（break / break-res）以及 QuickJS 脚本仅桌面端直接可用；移动端可在「协同 → 桌面桥接」开启后复用桌面规则。",
            "Note: host-filesystem map-local/cert/proto, loopback webhooks, blocking breakpoints (break / break-res), and QuickJS scripts are desktop-only; turn on Sync -> Desktop Bridge to use desktop rules from your phone.",
        )),
        TypeRole::Caption,
    )
    .w_full()
    .px_4()
    .text_color(fg_muted());

    scroll()
        .w_full()
        .max_h(move || px((window().height.0 * 0.78).max(260.0)))
        .child(uncull_nested_scroll(sections.child(desktop_note)))
}

fn example_template_row(state: MobileAppState, tpl: RuleTemplate) -> AnyElement {
    button()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT + 12.0))
        .px_4()
        .py_2p5()
        .gap_1()
        .flex_col()
        .items_start()
        .bg(AdaptiveColor::TRANSPARENT)
        .active(|s| {
            s.bg(touch_cell_pressed_bg())
                .duration(move || motion_ms(MOTION_PRESS_MS))
        })
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt(tpl.label_zh, tpl.label_en))
        .accessibility_hint(Some(SharedString::from(tpl.rule_line)))
        .on_press(move || {
            state.append_rule_snippet(tpl.rule_line);
            state.rule_group_sheet.examples_open.set(false);
            state.notify("已插入规则示例", "Inserted rule example", false);
        })
        .child(
            ui_row_between()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    apply_type_role(text(tr(tpl.label_zh, tpl.label_en)), TypeRole::Body)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(glyph_px(13.0, || Glyph::Plus, || color(accent_blue_text()))),
        )
        .child(
            apply_type_role(text(tr(tpl.desc_zh, tpl.desc_en)), TypeRole::Caption)
                .w_full()
                .text_color(fg_muted()),
        )
        .child(
            apply_type_role(mono(tpl.rule_line), TypeRole::Mono)
                .w_full()
                .text_color(accent_blue_text()),
        )
        .into_element()
}
