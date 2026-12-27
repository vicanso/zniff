//! Per-mode parameter panels rendered inside the visual "Create Rule for This Flow" sheet.

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{tr, tr_opt};
use zniff_ui::kit::{
    ui_cell_text_input, ui_chip, ui_col, ui_group_section, ui_group_text, ui_inset_group,
    ui_list_separator,
};

use crate::quick_rule_sheet::segmented_choice_track;
use crate::state::MobileAppState;
use crate::state_quick_rule::{
    BLOCK_PRESETS, DELAY_PRESETS, HEADER_PRESETS, JSON_MOCK_PRESETS, MOCK_STATUS_PRESETS,
    MockSubKind, QuickRuleKind,
};

/// Parameter editor panel for the active [`QuickRuleKind`].
pub(super) fn quick_rule_params_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let kind_sig = state.quick_rule.kind;
    view().w_full().child(dynamic(move || {
        let st = state.clone();
        match kind_sig.get() {
            QuickRuleKind::Delay => delay_params_panel(st).into_element(),
            QuickRuleKind::Block => block_params_panel(st).into_element(),
            QuickRuleKind::Header => header_params_panel(st, langs).into_element(),
            QuickRuleKind::Mock => mock_params_panel(st, langs).into_element(),
        }
    }))
}

fn mono_cell_input(
    value: impl Fn() -> String + 'static,
    a11y: impl IntoReactive<SharedString> + 'static,
    placeholder: &'static str,
    test_id: &'static str,
    on_change: impl Fn(&str) + 'static,
) -> Input {
    ui_cell_text_input(value, a11y, placeholder, on_change)
        .test_id(test_id)
        .auto_correct(false)
        .auto_capitalize(AutoCapitalize::None)
        .text_size(move || scaled_px(14.0))
        .style_with(|s| {
            s.font_family(move || {
                nsh_base::theme()
                    .font_mono
                    .clone()
                    .unwrap_or_else(|| "Menlo".into())
            })
        })
}

fn preset_chips_strip(
    items: &[&'static str],
    prefix: &'static str,
    active: impl Fn(&str) -> bool + Copy + 'static,
    on_pick: impl Fn(&'static str) + Copy + 'static,
) -> Scroll {
    scroll().horizontal().w_full().child(
        view()
            .flex_row()
            .px_4()
            .py_2p5()
            .gap_2()
            .items_center()
            .children(items.iter().copied().map(move |preset| {
                ui_chip(preset, move || active(preset), true)
                    .test_id(format!("{prefix}-{preset}").as_str())
                    .on_press(move || on_pick(preset))
            })),
    )
}

fn chips_and_input_group(
    presets: &[&'static str],
    chip_prefix: &'static str,
    value_sig: Signal<String>,
    a11y: impl IntoReactive<SharedString> + 'static,
    placeholder: &'static str,
    input_test_id: &'static str,
) -> View {
    let chips = preset_chips_strip(
        presets,
        chip_prefix,
        move |p| value_sig.with(|v| v.trim().eq_ignore_ascii_case(p)),
        move |p| value_sig.set(p.to_string()),
    );
    let input = mono_cell_input(
        move || value_sig.get(),
        a11y,
        placeholder,
        input_test_id,
        move |next| value_sig.set(next.to_string()),
    );
    ui_inset_group(vec![chips.into_element(), input.into_element()])
}

fn delay_params_panel(state: MobileAppState) -> impl IntoElement {
    let group = chips_and_input_group(
        DELAY_PRESETS,
        "quick-rule-delay",
        state.quick_rule.delay_spec,
        tr("延迟时长", "Delay Duration"),
        "300ms",
        "quick-rule-delay-input",
    );
    ui_group_section(
        ui_group_text(tr("延迟设置", "Delay Settings")),
        Some(
            tr(
                "支持 ms / s 整数单位（例如 300ms、2s）。",
                "Supports ms or s integer units (e.g. 300ms, 2s).",
            )
            .into_reactive(),
        ),
        group,
    )
}

fn block_params_panel(state: MobileAppState) -> impl IntoElement {
    let group = chips_and_input_group(
        BLOCK_PRESETS,
        "quick-rule-block",
        state.quick_rule.block_mode,
        tr("拦截方式", "Block Status or Drop"),
        "403",
        "quick-rule-block-input",
    );
    ui_group_section(
        ui_group_text(tr("拦截动作", "Block Action")),
        Some(
            tr(
                "输入 HTTP 状态码（100–599）或 drop 直接断开连接。",
                "Enter HTTP status code (100–599) or drop to close TCP.",
            )
            .into_reactive(),
        ),
        group,
    )
}

fn header_presets_strip(
    del_sig: Signal<bool>,
    key_sig: Signal<String>,
    val_sig: Signal<String>,
) -> Scroll {
    scroll().horizontal().w_full().child(
        view()
            .flex_row()
            .px_4()
            .py_2p5()
            .gap_2()
            .items_center()
            .children(HEADER_PRESETS.iter().copied().map(move |(hk, hv)| {
                ui_chip(
                    format!("{hk}: {hv}"),
                    move || {
                        !del_sig.get()
                            && key_sig.with(|k| k.trim().eq_ignore_ascii_case(hk))
                            && val_sig.with(|v| v.trim() == hv)
                    },
                    true,
                )
                .on_press(move || {
                    del_sig.set(false);
                    key_sig.set(hk.to_string());
                    val_sig.set(hv.to_string());
                })
            })),
    )
}

fn header_params_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let res_sig = state.quick_rule.header_res;
    let del_sig = state.quick_rule.header_del;
    let key_sig = state.quick_rule.header_key;
    let val_sig = state.quick_rule.header_val;

    let side_toggle = segmented_choice_track(
        tr_opt("方向", "Direction"),
        langs,
        move || res_sig.get(),
        move |next| res_sig.set(next),
        vec![
            (true, "响应头 res", "Response", "quick-rule-header-res"),
            (false, "请求头 req", "Request", "quick-rule-header-req"),
        ],
    );
    let op_toggle = segmented_choice_track(
        tr_opt("操作", "Operation"),
        langs,
        move || del_sig.get(),
        move |next| del_sig.set(next),
        vec![
            (false, "设置 set", "Set", "quick-rule-header-set"),
            (true, "删除 del", "Delete", "quick-rule-header-del"),
        ],
    );

    let key_input = mono_cell_input(
        move || key_sig.get(),
        tr("Header 名称", "Header Name"),
        "Cache-Control",
        "quick-rule-header-key",
        move |next| key_sig.set(next.to_string()),
    );
    let inputs = ui_col()
        .w_full()
        .child(header_presets_strip(del_sig, key_sig, val_sig))
        .child(ui_list_separator())
        .child(key_input)
        .child(when(
            move || !del_sig.get(),
            move || {
                ui_col()
                    .w_full()
                    .child(ui_list_separator())
                    .child(mono_cell_input(
                        move || val_sig.get(),
                        tr("Header 值", "Header Value"),
                        "no-store",
                        "quick-rule-header-val",
                        move |next| val_sig.set(next.to_string()),
                    ))
            },
        ));

    ui_group_section(
        ui_group_text(tr("请求 / 响应头改写", "Header Rewrite")),
        None,
        ui_col()
            .w_full()
            .gap_2()
            .child(side_toggle)
            .child(op_toggle)
            .child(ui_inset_group(vec![inputs.into_element()])),
    )
}

fn mock_params_panel(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let sub_sig = state.quick_rule.mock_sub;
    let switch_st = state.clone();
    let sub_toggle = segmented_choice_track(
        tr_opt("Mock 类型", "Mock Sub-mode"),
        langs,
        move || sub_sig.get(),
        move |next| switch_st.switch_mock_subkind(next),
        vec![
            (
                MockSubKind::Status,
                "状态码",
                "Status",
                "quick-rule-mock-status",
            ),
            (
                MockSubKind::Json,
                "JSON 字段",
                "JSON",
                "quick-rule-mock-json",
            ),
            (
                MockSubKind::Replace,
                "文本替换",
                "Replace",
                "quick-rule-mock-replace",
            ),
        ],
    );

    let body = view().w_full().child(dynamic(move || {
        let st = state.clone();
        match sub_sig.get() {
            MockSubKind::Status => chips_and_input_group(
                MOCK_STATUS_PRESETS,
                "quick-rule-mock-status-chip",
                st.quick_rule.mock_status,
                tr("Mock 状态码", "Mock Status Code"),
                "200",
                "quick-rule-mock-status-input",
            )
            .into_element(),
            MockSubKind::Json => mock_json_subpanel(st).into_element(),
            MockSubKind::Replace => mock_replace_subpanel(st).into_element(),
        }
    }));

    ui_group_section(
        ui_group_text(tr("Mock 响应设置", "Mock Response")),
        None,
        ui_col().w_full().gap_2().child(sub_toggle).child(body),
    )
}

fn mock_json_subpanel(state: MobileAppState) -> impl IntoElement {
    let path_sig = state.quick_rule.mock_json_path;
    let val_sig = state.quick_rule.mock_json_val;
    let chips = scroll().horizontal().w_full().child(
        view()
            .flex_row()
            .px_4()
            .py_2p5()
            .gap_2()
            .items_center()
            .children(JSON_MOCK_PRESETS.iter().copied().map(move |(jp, jv)| {
                ui_chip(
                    format!("{jp} = {jv}"),
                    move || path_sig.with(|p| p.trim() == jp) && val_sig.with(|v| v.trim() == jv),
                    true,
                )
                .on_press(move || {
                    path_sig.set(jp.to_string());
                    val_sig.set(jv.to_string());
                })
            })),
    );
    let path_in = mono_cell_input(
        move || path_sig.get(),
        tr("JSON 路径", "JSON Path"),
        "data.enabled",
        "quick-rule-mock-json-path",
        move |next| path_sig.set(next.to_string()),
    );
    let val_in = mono_cell_input(
        move || val_sig.get(),
        tr("JSON 值", "JSON Value"),
        "true",
        "quick-rule-mock-json-val",
        move |next| val_sig.set(next.to_string()),
    );
    ui_inset_group(vec![
        chips.into_element(),
        path_in.into_element(),
        val_in.into_element(),
    ])
}

fn mock_replace_subpanel(state: MobileAppState) -> impl IntoElement {
    let from_sig = state.quick_rule.mock_replace_from;
    let to_sig = state.quick_rule.mock_replace_to;
    let from_in = mono_cell_input(
        move || from_sig.get(),
        tr("查找文本", "Find Text"),
        "old_token",
        "quick-rule-mock-replace-from",
        move |next| from_sig.set(next.to_string()),
    );
    let to_in = mono_cell_input(
        move || to_sig.get(),
        tr("替换为（可留空）", "Replace With (optional)"),
        "new_token",
        "quick-rule-mock-replace-to",
        move |next| to_sig.set(next.to_string()),
    );
    ui_inset_group(vec![from_in.into_element(), to_in.into_element()])
}
