//! Timeline session marker insertion modal and selected-marker detail card (E5).

#[allow(unused_imports)]
use super::*;

const PRESETS_ZH: &[&str] = &["开始测试", "登录流程", "下单支付", "复现问题"];
const PRESETS_EN: &[&str] = &["Start test", "Login", "Checkout", "Repro"];

/// Builds a valid whitespace-free `mark:<token>` filter term for a marker label.
pub(crate) fn marker_filter_token(label: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return "mark:".to_string();
    }
    let token = trimmed
        .split_whitespace()
        .max_by_key(|part| part.chars().count())
        .unwrap_or(trimmed);
    format!("mark:{token}")
}

fn submit_marker(controls: &Arc<Controls>, open: Signal<bool>, draft: Signal<String>, lang: Lang) {
    if guard_read_only_tab(controls) {
        open.set(false);
        return;
    }
    let raw = draft.get_untracked();
    let label = raw.trim();
    let final_label = if label.is_empty() {
        t(lang, "时间标记", "Marker").to_string()
    } else {
        label.to_string()
    };
    controls.hub.add_marker(final_label);
    draft.set(String::new());
    open.set(false);
}

fn apply_marker_rename(
    controls: &Controls,
    selected: Signal<Option<u64>>,
    edit_label: Signal<String>,
) {
    if guard_read_only_tab(controls) {
        return;
    }
    let next = edit_label.get_untracked();
    if !next.trim().is_empty()
        && let Some(id) = selected.get_untracked()
    {
        controls.hub.rename_marker(id, next);
    }
}

pub(crate) fn marker_modal(open: Signal<bool>, controls: Arc<Controls>) -> impl IntoElement {
    let draft = signal(String::new());
    let focus = element_ref();
    let focus_job = stored(None::<Spawned<()>>);
    let langs = ui_langs();

    effect(move || {
        if open.get() {
            draft.set(String::new());
            focus_job.replace(Some(set_timeout(Duration::from_millis(20), move || {
                focus.focus()
            })));
        } else {
            focus_job.replace(None);
        }
    });

    ui_modal_shell(
        move || open.get(),
        nsh_core::keymap::When::Always,
        tr_opt("时间标记", "Session Marker"),
        move || open.set(false),
        None,
        move || {
            let controls_submit = controls.clone();
            let controls_enter = controls.clone();
            let controls_presets = controls.clone();
            let badge = format_shortcut_badge("mod+shift+m", is_apple_platform());
            ui_modal_card()
                .w(move || px((window().width.0 - 32.0).clamp(280.0, 420.0)))
                .p_4()
                .gap_3()
                .child(marker_modal_header(open, badge))
                .child(
                    ui_text_input(
                        move || draft.get(),
                        tr("标记名称", "Marker name"),
                        tr(
                            "输入标记名称（如：开始测登录）",
                            "Marker name (e.g. Start login test)",
                        ),
                        move |v| draft.set(v.to_string()),
                    )
                    .h(move || scaled_px(ControlSize::Md.height()))
                    .bg(bg_canvas())
                    .element_ref(&focus)
                    .on_submit(move |_: &str| {
                        submit_marker(&controls_enter, open, draft, ui_lang(langs))
                    }),
                )
                .child(marker_preset_chips(controls_presets, open, draft))
                .child(marker_modal_footer(controls_submit, open, draft))
        },
    )
}

fn marker_modal_header(open: Signal<bool>, badge: String) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    text(tr("插入会话标记", "Insert session marker"))
                        .text_size(px(TEXT_LG))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                )
                .child(ui_badge(badge, BadgeTone::Neutral)),
        )
        .child(ui_modal_close_button(move || open.set(false)))
}

fn marker_preset_chips(
    controls: Arc<Controls>,
    open: Signal<bool>,
    draft: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            text(tr("常用：", "Quick:"))
                .text_size(px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .children((0..PRESETS_ZH.len()).map(move |idx| {
            let controls = controls.clone();
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .h(move || scaled_px(24.0))
                .border_1()
                .border_color(border_control())
                .on_press(move || {
                    if guard_read_only_tab(&controls) {
                        open.set(false);
                        return;
                    }
                    controls
                        .hub
                        .add_marker(t(ui_lang(langs), PRESETS_ZH[idx], PRESETS_EN[idx]));
                    draft.set(String::new());
                    open.set(false);
                })
                .child(
                    compact_control_text(tr(PRESETS_ZH[idx], PRESETS_EN[idx]), TEXT_XS)
                        .text_color(fg_secondary()),
                )
        }))
}

fn marker_modal_footer(
    controls: Arc<Controls>,
    open: Signal<bool>,
    draft: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .flex_row()
        .items_center()
        .justify_end()
        .gap_2()
        .pt_1()
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Sm)
                .border_1()
                .border_color(border_control())
                .on_press(move || open.set(false))
                .child(control_text(tr("取消", "Cancel")).text_color(fg_secondary())),
        )
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .border_1()
                .border_color(accent_blue_border())
                .on_press(move || submit_marker(&controls, open, draft, ui_lang(langs)))
                .child(
                    control_text(tr("插入标记", "Add marker"))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg_on_accent()),
                ),
        )
}

fn marker_detail_header(
    shown: Shown,
    controls: &Arc<Controls>,
    selected: Signal<Option<u64>>,
    langs: Signal<Option<Lang>>,
) -> View {
    let c_cnt = controls.clone();
    view()
        .gap_3()
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(ui_badge("MARK", BadgeTone::Accent))
                        .child(
                            text(move || -> SharedString {
                                let label = shown.url.get();
                                if label.is_empty() {
                                    t(ui_lang(langs), "时间标记", "Marker").into()
                                } else {
                                    label.into()
                                }
                            })
                            .text_size(px(TEXT_LG))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg_primary()),
                        ),
                )
                .child(
                    mono(move || -> SharedString { shown.metrics.get().into() })
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted()),
                ),
        )
        .child(
            text(move || -> SharedString {
                let lang = ui_lang(langs);
                let count = selected
                    .get()
                    .map(|id| with_active_session(&c_cnt, |s| s.flows_in_marker_section(id)))
                    .unwrap_or(0);
                match lang {
                    Lang::Zh => format!("此标记段包含 {count} 条流量"),
                    Lang::En => format!("{count} flows in this marker section"),
                }
                .into()
            })
            .text_size(px(TEXT_SM))
            .text_color(fg_secondary()),
        )
}

fn marker_rename_row(
    controls: &Arc<Controls>,
    selected: Signal<Option<u64>>,
    edit_label: Signal<String>,
) -> impl IntoElement {
    let (c_ro, c_ren, c_ren_enter) = (controls.clone(), controls.clone(), controls.clone());
    when(
        move || !is_active_tab_read_only(&c_ro),
        move || {
            let (c_re, c_r) = (c_ren_enter.clone(), c_ren.clone());
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    ui_text_input(
                        move || edit_label.get(),
                        tr("重命名标记", "Rename marker"),
                        tr("重命名标记…", "Rename marker…"),
                        move |v| edit_label.set(v.to_string()),
                    )
                    .flex_1()
                    .bg(bg_canvas())
                    .on_submit(move |_: &str| apply_marker_rename(&c_re, selected, edit_label)),
                )
                .child(
                    ui_button(ButtonVariant::Secondary, ControlSize::Sm)
                        .border_1()
                        .border_color(border_control())
                        .disabled(move || edit_label.get().trim().is_empty())
                        .on_press(move || apply_marker_rename(&c_r, selected, edit_label))
                        .child(control_text(tr("重命名", "Rename")).text_color(fg_secondary())),
                )
        },
    )
}

fn marker_detail_actions(
    shown: Shown,
    controls: &Arc<Controls>,
    selected: Signal<Option<u64>>,
    list_filter: Signal<String>,
) -> View {
    let (c_copy, c_ro_del, c_del) = (controls.clone(), controls.clone(), controls.clone());
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .pt_1()
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Sm)
                .border_1()
                .border_color(accent_blue_border())
                .bg(accent_blue_soft())
                .hover(|s| s.bg(accent_blue_soft_hover()))
                .on_press(move || list_filter.set(marker_filter_token(&shown.url.get_untracked())))
                .child(
                    control_text(tr("只看此标记段", "Filter this section"))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(accent_blue_text()),
                ),
        )
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Sm)
                .border_1()
                .border_color(border_control())
                .on_press(move || {
                    set_clipboard(shown.url.get_untracked());
                    set_status(&c_copy, StatusMsg::CopiedMarker);
                })
                .child(
                    control_text(tr("复制标记名称", "Copy marker label"))
                        .text_color(fg_secondary()),
                ),
        )
        .child(when(
            move || !is_active_tab_read_only(&c_ro_del),
            move || {
                let c_del = c_del.clone();
                ui_timed_confirm_danger_button(
                    ControlSize::Sm,
                    tr("删除标记", "Delete marker"),
                    tr("确认删除？", "Confirm delete?"),
                    move || {
                        if !guard_read_only_tab(&c_del)
                            && let Some(id) = selected.get_untracked()
                        {
                            c_del.hub.remove_marker(id);
                            selected.set(None);
                        }
                    },
                )
            },
        ))
}

/// Detail card rendered in the right pane when a timeline marker row is selected.
pub(crate) fn marker_detail_card(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    list_filter: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    let edit_label = signal(String::new());
    effect(move || edit_label.set(shown.url.get()));
    let c_ro_note = controls.clone();

    uncull_nested_scroll(view())
        .pl_3p5()
        .pr_5()
        .py_3p5()
        .gap_3()
        .child(
            ui_card()
                .p_4()
                .gap_3()
                .border_color(accent_blue_border())
                .child(marker_detail_header(shown, &controls, selected, langs))
                .child(marker_rename_row(&controls, selected, edit_label))
                .child(when(
                    move || is_active_tab_read_only(&c_ro_note),
                    move || {
                        text(tr(
                            "只读导入会话：无法重命名或删除时间标记",
                            "Read-only imported tab: markers cannot be renamed or deleted",
                        ))
                        .text_size(px(TEXT_XS))
                        .text_color(fg_muted())
                    },
                ))
                .child(marker_detail_actions(
                    shown,
                    &controls,
                    selected,
                    list_filter,
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_filter_token_picks_valid_token() {
        assert_eq!(marker_filter_token(""), "mark:");
        assert_eq!(marker_filter_token("开始测登录"), "mark:开始测登录");
        assert_eq!(marker_filter_token("Start login test"), "mark:login");
    }

    #[test]
    fn filter_autocomplete_supports_mark_prefix_and_values() {
        let mut s = session::Session::default();
        s.add_marker("login");
        s.add_marker("checkout");
        let flows = s.flows();
        let facets = s.facets();
        let catalog = FilterSuggestionsCatalog::from_flows(flows.iter(), &facets);
        assert_eq!(catalog.markers, vec!["login", "checkout"]);
        assert!(validate_filter_syntax("mark:").is_empty());
        assert!(validate_filter_syntax("-mark:").is_empty());
        assert!(validate_filter_syntax("mark:login").is_empty());
        let suggestions = suggest_filter_completions("mark:lo", &catalog, Lang::En);
        assert!(
            suggestions
                .iter()
                .any(|item| item.insert_token == "mark:login")
        );
    }
}
