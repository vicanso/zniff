//! Watch rule automatic action draft controls, state transitions, and row badges.

#[allow(unused_imports)]
use super::*;
use nsh_core::element::{LinkedSignal, linked_signal};

#[derive(Clone, Copy)]
pub(super) struct WatchActionDraftSignals {
    pub(super) auto_pin: Signal<bool>,
    pub(super) auto_color: Signal<Option<session::FlowColor>>,
    pub(super) auto_comment: Signal<String>,
    pub(super) webhook_url: Signal<String>,
}

impl WatchActionDraftSignals {
    pub(super) fn new() -> Self {
        Self {
            auto_pin: signal(false),
            auto_color: signal(None),
            auto_comment: signal(String::new()),
            webhook_url: signal(String::new()),
        }
    }

    pub(super) fn reset(self) {
        self.auto_pin.set(false);
        self.auto_color.set(None);
        self.auto_comment.set(String::new());
        self.webhook_url.set(String::new());
    }

    pub(super) fn load_from(self, rule: &config::WatchRule) {
        self.auto_pin.set(rule.auto_pin);
        self.auto_color.set(rule.resolved_auto_color());
        self.auto_comment.set(rule.auto_comment.clone());
        self.webhook_url.set(rule.webhook_url.clone());
    }

    pub(super) fn apply_to(self, rule: &mut config::WatchRule) {
        rule.auto_pin = self.auto_pin.get_untracked();
        rule.auto_color = self
            .auto_color
            .get_untracked()
            .map(|c| c.as_str().to_string());
        rule.auto_comment = self.auto_comment.get_untracked().trim().to_string();
        rule.webhook_url =
            crate::rules::parse_loopback_watch_webhook_url(&self.webhook_url.get_untracked())
                .unwrap_or_default();
    }

    pub(super) fn webhook_valid(self) -> bool {
        config::is_valid_watch_webhook_input(&self.webhook_url.get())
    }
}

#[derive(Clone, Copy)]
pub(super) struct WatchEditState {
    pub(super) editing_filter: LinkedSignal<Option<String>>,
    pub(super) draft: WatchActionDraftSignals,
}

impl WatchEditState {
    pub(super) fn new(open: Signal<bool>) -> Self {
        Self {
            editing_filter: linked_signal(move || {
                let _ = open.get();
                None
            }),
            draft: WatchActionDraftSignals::new(),
        }
    }
}

pub(super) fn close_watch_action_editor(edit: WatchEditState) {
    edit.editing_filter.set(None);
    edit.draft.reset();
}

pub(super) fn toggle_watch_action_editor(edit: WatchEditState, rule: &config::WatchRule) {
    let same = edit
        .editing_filter
        .get_untracked()
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case(&rule.filter));
    if same {
        close_watch_action_editor(edit);
        return;
    }
    edit.draft.load_from(rule);
    edit.editing_filter.set(Some(rule.filter.clone()));
}

fn watch_color_swatch(
    auto_color: Signal<Option<session::FlowColor>>,
    swatch: session::FlowColor,
) -> impl IntoElement {
    let langs = ui_langs();
    view()
        .tooltip(ui_tooltip(move || {
            let lang = ui_lang(langs);
            SharedString::from(format!(
                "{} {}",
                t(lang, "自动标记颜色", "Auto highlight"),
                swatch.label_full(lang)
            ))
        }))
        .child(
            button()
                .w(move || scaled_chrome_px(20.0))
                .h(move || scaled_chrome_px(20.0))
                .p_0()
                .rounded_full()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(move || {
                    ui_pick(
                        auto_color.get() == Some(swatch),
                        flow_color_dot(swatch),
                        border_control(),
                    )
                })
                .bg(move || {
                    ui_pick(
                        auto_color.get() == Some(swatch),
                        bg_control_active(),
                        AdaptiveColor::TRANSPARENT,
                    )
                })
                .hover(|s| s.bg(bg_control_hover()))
                .focus_visible(apply_focus_ring)
                .accessibility_label(move || {
                    let lang = ui_lang(langs);
                    Some(SharedString::from(format!(
                        "{} {}",
                        t(lang, "自动颜色", "Auto color"),
                        swatch.label_full(lang)
                    )))
                })
                .on_press(move || {
                    let next = if auto_color.get_untracked() == Some(swatch) {
                        None
                    } else {
                        Some(swatch)
                    };
                    auto_color.set(next);
                })
                .child(
                    view()
                        .w(px(12.0))
                        .h(px(12.0))
                        .rounded_full()
                        .bg(flow_color_dot(swatch)),
                ),
        )
}

fn watch_color_picker_row(auto_color: Signal<Option<session::FlowColor>>) -> impl IntoElement {
    let swatches = session::FlowColor::ALL
        .into_iter()
        .fold(ui_row().items_center().gap_1(), |row, col| {
            row.child(watch_color_swatch(auto_color, col))
        })
        .child(when(
            move || auto_color.get().is_some(),
            move || {
                ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                    .h(move || scaled_chrome_px(20.0))
                    .px_1p5()
                    .accessibility_label(tr_opt("清除自动颜色", "Clear auto color"))
                    .on_press(move || auto_color.set(None))
                    .child(
                        control_text(tr("清除", "Clear"))
                            .text_size(move || scaled_chrome_px(TEXT_XS))
                            .text_color(fg_muted()),
                    )
            },
        ));

    ui_row()
        .w_full()
        .justify_between()
        .items_center()
        .gap_1p5()
        .child(
            text(tr("自动颜色", "Auto color"))
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(fg_muted()),
        )
        .child(swatches)
}

pub(super) fn watch_action_fields_panel(
    fields: WatchActionDraftSignals,
    on_submit: Rc<dyn Fn()>,
) -> impl IntoElement {
    let submit_comment = Rc::clone(&on_submit);
    view()
        .w_full()
        .p_2()
        .gap_1p5()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border_control())
        .bg(bg_chrome())
        .child(
            view()
                .tooltip(ui_tooltip(tr(
                    "命中新流量时自动星标（受 32 条星标上限保护，达上限自动跳过）",
                    "Auto-pin newly matched flows (respects 32-pin cap and skips safely when full)",
                )))
                .child(
                    ui_row()
                        .items_center()
                        .gap_1p5()
                        .child(ui_checkbox(
                            move || fields.auto_pin.get(),
                            tr_opt("自动星标命中流量", "Auto-pin matched flows"),
                            move |on| fields.auto_pin.set(on),
                        ))
                        .child(
                            text(tr("命中后自动星标", "Auto-pin matched flows"))
                                .text_size(move || scaled_px(TEXT_XS))
                                .text_color(fg_secondary()),
                        ),
                ),
        )
        .child(watch_color_picker_row(fields.auto_color))
        .child(
            ui_text_input(
                move || fields.auto_comment.get(),
                tr("自动附加备注标签", "Auto tag comment"),
                tr(
                    "自动附加备注标签（如：[5xx]）",
                    "Auto tag comment (e.g. [5xx])",
                ),
                move |v| fields.auto_comment.set(v.to_string()),
            )
            .px_2()
            .bg(bg_canvas())
            .text_color(fg_secondary())
            .on_submit(move |_: &str| submit_comment()),
        )
        .child(
            view()
                .w_full()
                .gap_1()
                .tooltip(ui_tooltip(tr(
                    "命中新流量时直连 POST JSON 到本机回环（不走代理，超时 2 秒）",
                    "Direct loopback POST JSON on new matches (bypasses proxy, 2s timeout)",
                )))
                .child(
                    ui_text_input(
                        move || fields.webhook_url.get(),
                        tr("回环 Webhook 地址", "Loopback webhook URL"),
                        tr(
                            "回环 Webhook（如 http://127.0.0.1:9100/watch）",
                            "Loopback webhook (e.g. http://127.0.0.1:9100/watch)",
                        ),
                        move |v| fields.webhook_url.set(v.to_string()),
                    )
                    .px_2()
                    .bg(bg_canvas())
                    .text_color(fg_secondary())
                    .on_submit(move |_: &str| on_submit()),
                )
                .child(when(
                    move || !fields.webhook_valid(),
                    move || {
                        text(tr(
                            "仅允许本机回环地址 http(s)://127.0.0.1、localhost 或 [::1]",
                            "Loopback only: http(s)://127.0.0.1, localhost, or [::1]",
                        ))
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(status_err_fg())
                    },
                )),
        )
}

pub(super) fn watch_rule_action_badges(
    item: ReadSignal<(usize, config::WatchRule)>,
) -> impl IntoElement {
    let has_any = move || item.with(|(_, r)| r.has_actions());
    when(has_any, move || {
        ui_row()
            .items_center()
            .gap_1()
            .mt_0p5()
            .child(when(
                move || item.with(|(_, r)| r.resolved_auto_color().is_some()),
                move || {
                    view().w(px(8.0)).h(px(8.0)).rounded_full().bg(move || {
                        item.with(|(_, r)| {
                            r.resolved_auto_color()
                                .map(flow_color_dot)
                                .unwrap_or(AdaptiveColor::TRANSPARENT)
                        })
                    })
                },
            ))
            .child(when(
                move || item.with(|(_, r)| r.auto_pin),
                move || ui_tone_badge(tr("星标", "Pin"), || BadgeTone::Accent),
            ))
            .child(when(
                move || item.with(|(_, r)| !r.auto_comment.trim().is_empty()),
                move || {
                    ui_tone_badge(
                        move || {
                            item.with(|(_, r)| {
                                let c = r.auto_comment.trim();
                                let mut out: String = c.chars().take(12).collect();
                                if c.chars().count() > 12 {
                                    out.push('…');
                                }
                                SharedString::from(out)
                            })
                        },
                        || BadgeTone::Neutral,
                    )
                },
            ))
            .child(when(
                move || item.with(|(_, r)| r.resolved_webhook_url().is_some()),
                move || ui_tone_badge(tr("Hook", "Hook"), || BadgeTone::Ok),
            ))
    })
}

pub(super) fn watch_rule_inline_editor(
    rule_filter: String,
    edit: WatchEditState,
    on_save: Rc<dyn Fn()>,
) -> impl IntoElement {
    let filter_cmp = rule_filter.clone();
    let is_open = move || {
        edit.editing_filter.with(|cur| {
            cur.as_deref()
                .is_some_and(|f| f.eq_ignore_ascii_case(&filter_cmp))
        })
    };
    when(is_open, move || {
        let on_save_btn = Rc::clone(&on_save);
        let on_save_submit = Rc::clone(&on_save);
        view()
            .w_full()
            .pt_1p5()
            .gap_1p5()
            .child(watch_action_fields_panel(edit.draft, on_save_submit))
            .child(
                ui_row()
                    .w_full()
                    .justify_end()
                    .items_center()
                    .gap_1p5()
                    .child(
                        ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                            .h(move || scaled_chrome_px(24.0))
                            .px_2()
                            .accessibility_label(tr_opt("取消编辑动作", "Cancel action edits"))
                            .on_press(move || close_watch_action_editor(edit))
                            .child(
                                control_text(tr("取消", "Cancel"))
                                    .text_size(move || scaled_chrome_px(TEXT_XS)),
                            ),
                    )
                    .child(
                        ui_button(ButtonVariant::Primary, ControlSize::Xs)
                            .h(move || scaled_chrome_px(24.0))
                            .px_2p5()
                            .disabled(move || !edit.draft.webhook_valid())
                            .accessibility_label(tr_opt("保存提醒动作", "Save watch actions"))
                            .on_press(move || on_save_btn())
                            .child(
                                control_text(tr("保存动作", "Save actions"))
                                    .text_size(move || scaled_chrome_px(TEXT_XS))
                                    .text_color(fg_on_accent()),
                            ),
                    ),
            )
    })
}
