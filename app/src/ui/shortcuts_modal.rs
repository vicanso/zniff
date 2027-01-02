#[allow(unused_imports)]
use super::*;

use nsh_core::keymap::Keystroke;
use nsh_core::platform::Os;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShortcutEntry {
    pub(crate) action: Option<ShortcutAction>,
    pub(crate) keys: &'static [&'static str],
    pub(crate) zh: &'static str,
    pub(crate) en: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShortcutSection {
    pub(crate) title_zh: &'static str,
    pub(crate) title_en: &'static str,
    pub(crate) items: &'static [ShortcutEntry],
}

pub(crate) const SHORTCUT_SECTIONS: &[ShortcutSection] = &[
    ShortcutSection {
        title_zh: "导航与视图",
        title_en: "Navigation & View",
        items: &[
            ShortcutEntry {
                action: None,
                keys: &["up", "down"],
                zh: "在过滤列表中切换选中流量",
                en: "Select previous / next flow",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::FocusFilter),
                keys: &["mod+f"],
                zh: "聚焦列表过滤输入框",
                en: "Focus list filter input",
            },
            ShortcutEntry {
                action: None,
                keys: &["escape"],
                zh: "收起弹窗 / 编辑框，或取消选中回到统计视图",
                en: "Close modal / editor, or deselect to summary",
            },
        ],
    },
    ShortcutSection {
        title_zh: "抓包与操作",
        title_en: "Capture & Actions",
        items: &[
            ShortcutEntry {
                action: Some(ShortcutAction::ClearSession),
                keys: &["mod+k"],
                zh: "清空会话流量（5 秒内可撤销）",
                en: "Clear session flows (5s undo)",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::ReplayFlow),
                keys: &["mod+r"],
                zh: "重放当前选中的流量",
                en: "Replay selected flow",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::InsertMarker),
                keys: &["mod+shift+m"],
                zh: "插入会话时间标记",
                en: "Insert session marker",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::SaveSession),
                keys: &["mod+s"],
                zh: "保存当前会话（HAR 1.2 无损元数据）",
                en: "Save current session (lossless HAR 1.2)",
            },
            #[cfg(not(target_arch = "wasm32"))]
            ShortcutEntry {
                action: Some(ShortcutAction::OpenSession),
                keys: &["mod+o"],
                zh: "打开已保存的会话文件（新建只读标签页）",
                en: "Open a saved session file (new tab)",
            },
            ShortcutEntry {
                action: None,
                keys: &["mod+enter"],
                zh: "在编辑重发 / 断点框内一键发送或放行",
                en: "Send composed request or resume breakpoint",
            },
            ShortcutEntry {
                action: None,
                keys: &["enter"],
                zh: "在 URL 输入框内直接发送（非 curl 粘贴）",
                en: "Submit from URL input (non-curl)",
            },
        ],
    },
    ShortcutSection {
        title_zh: "全局与帮助",
        title_en: "Global & Help",
        items: &[
            ShortcutEntry {
                action: Some(ShortcutAction::CommandPalette),
                keys: &["mod+shift+p"],
                zh: "打开 / 关闭命令面板",
                en: "Toggle Command Palette",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::OpenSettings),
                keys: &["mod+,"],
                zh: "打开 / 关闭设置窗口",
                en: "Toggle Settings",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::ZoomIn),
                keys: &["mod+="],
                zh: "放大界面与字体缩放",
                en: "Zoom in UI & font size",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::ZoomOut),
                keys: &["mod+-"],
                zh: "缩小界面与字体缩放",
                en: "Zoom out UI & font size",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::ZoomReset),
                keys: &["mod+0"],
                zh: "重置界面与字体缩放",
                en: "Reset UI & font size",
            },
            ShortcutEntry {
                action: Some(ShortcutAction::OpenShortcuts),
                keys: &["shift+/", "mod+/"],
                zh: "打开 / 关闭快捷键速查",
                en: "Toggle Keyboard Shortcuts",
            },
        ],
    },
];

pub(crate) fn format_shortcut_badge(spec: &str, apple: bool) -> String {
    match spec {
        "shift+/" => "?".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "escape" => "Esc".to_string(),
        "enter" => "Enter".to_string(),
        _ => Keystroke::parse_with(spec, apple)
            .map(|k| k.label(if apple { Os::MacOs } else { Os::Linux }, apple))
            .unwrap_or_else(|_| spec.to_string()),
    }
}

pub(crate) fn is_apple_platform() -> bool {
    nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"))
}

pub(crate) fn shortcuts_modal(open: Signal<bool>) -> impl IntoElement {
    let bindings = use_context::<ProfileSignals>()
        .map(|p| p.shortcuts)
        .unwrap_or_else(ShortcutBindings::default_only);
    let controls = use_context::<Arc<Controls>>();

    effect(move || {
        if !open.get() {
            untracked(|| bindings.notice.set(None));
        }
    });

    let controls_header = controls.clone();
    ui_modal(
        move || open.get(),
        tr_opt("键盘快捷键", "Keyboard Shortcuts"),
        move || open.set(false),
    )
    .width(360.0, 560.0)
    .header(move || {
        let apple = is_apple_platform();
        let controls_reset = controls_header.clone();
        let header_controls = ui_row()
            .gap_1p5()
            .child(when(
                move || bindings.has_any_overrides(),
                move || {
                    let c = controls_reset.clone();
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .accessibility_label(tr_opt("恢复默认快捷键", "Reset all shortcuts"))
                        .on_press(move || bindings.reset_all(c.as_ref()))
                        .child(
                            compact_control_text(tr("恢复默认", "Reset Defaults"), TEXT_XS)
                                .text_color(accent_blue_text()),
                        )
                },
            ))
            .child(when(
                move || {
                    bindings
                        .effective_spec(ShortcutAction::OpenShortcuts)
                        .is_some()
                },
                move || {
                    keycap_badge(bindings.effective_badge(ShortcutAction::OpenShortcuts, apple))
                },
            ));
        ui_modal_header(
            tr("快捷键速查", "Keyboard Shortcuts"),
            Some(header_controls.into_element()),
            move || open.set(false),
        )
        .into_element()
    })
    .footer(move || {
        ui_modal_close_footer(
            Some((
                "点击右侧键帽录制自定义快捷键（Backspace 清空，Esc 取消）",
                "Click a keycap to record a custom shortcut (Backspace clears, Esc cancels)",
            )),
            "关闭",
            "Close",
            move || open.set(false),
        )
        .into_element()
    })
    .render(move || {
        let apple = is_apple_platform();
        let langs = ui_langs();
        let c = controls.clone();
        view()
            .w_full()
            .p_4()
            .gap_3p5()
            .flex_col()
            .child(when(
                move || bindings.notice.with(Option::is_some),
                move || {
                    ui_reactive_banner(
                        || BadgeTone::Warn,
                        ui_xs(move || -> SharedString {
                            let lang = ui_lang(langs);
                            bindings
                                .notice
                                .with(|opt| opt.as_ref().map(|n| n.text(lang)).unwrap_or_default())
                                .into()
                        })
                        .text_color(status_warn_fg()),
                    )
                },
            ))
            .children(
                SHORTCUT_SECTIONS
                    .iter()
                    .map(move |section| shortcut_section_view(section, apple, bindings, c.clone())),
            )
            .into_element()
    })
}

fn shortcut_section_view(
    section: &ShortcutSection,
    apple: bool,
    bindings: ShortcutBindings,
    controls: Option<Arc<Controls>>,
) -> impl IntoElement {
    let rows = section
        .items
        .iter()
        .fold(view().w_full().gap_1p5().flex_col(), |col, item| {
            let right: AnyElement = match item.action {
                Some(action) => {
                    shortcut_editor_cell(action, *item, apple, bindings, controls.clone())
                        .into_element()
                }
                None => readonly_shortcut_badges(item.keys, apple).into_element(),
            };
            col.child(
                view()
                    .w_full()
                    .px_2p5()
                    .py_1p5()
                    .rounded(px(RADIUS_MD))
                    .bg(bg_code())
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        text(tr(item.zh, item.en))
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(TEXT_SM))
                            .text_color(fg_primary()),
                    )
                    .child(right),
            )
        });
    view()
        .w_full()
        .gap_1p5()
        .flex_col()
        .child(ui_group_label(tr(section.title_zh, section.title_en)))
        .child(rows)
}

fn shortcut_editor_cell(
    action: ShortcutAction,
    item: ShortcutEntry,
    apple: bool,
    bindings: ShortcutBindings,
    controls: Option<Arc<Controls>>,
) -> impl IntoElement {
    let focused = signal(false);
    let has_alias_question = action == ShortcutAction::OpenShortcuts;
    let is_custom = move || bindings.is_overridden(action);
    let is_unbound = move || bindings.effective_spec(action).is_none();
    let controls_rec = controls.clone();

    ui_row()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .child(when(
            move || has_alias_question,
            move || {
                ui_row()
                    .items_center()
                    .gap_1()
                    .child(keycap_badge("?".to_string()))
                    .child(text("/").text_size(px(TEXT_XS)).text_color(fg_muted()))
            },
        ))
        .child(
            nsh_base::shortcut_input()
                .value(move || {
                    Some(SharedString::from(
                        bindings.effective_spec(action).unwrap_or_default(),
                    ))
                })
                .placeholder(tr_opt("未绑定", "Unbound"))
                .accessibility_label(tr_opt(item.zh, item.en))
                .h(move || scaled_px(24.0))
                .min_w(px(52.0))
                .px_2()
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(move || {
                    if focused.get() {
                        accent_blue()
                    } else if is_custom() {
                        accent_blue_border()
                    } else {
                        border_control()
                    }
                })
                .bg(move || ui_pick(focused.get(), accent_blue_soft(), bg_control()))
                .hover(|s| s.bg(bg_control_hover()))
                .focus_visible(apply_focus_ring)
                .items_center()
                .justify_center()
                .text_size(move || scaled_px(TEXT_XS))
                .text_color(move || {
                    if focused.get() || is_custom() {
                        accent_blue_text()
                    } else if is_unbound() {
                        fg_muted()
                    } else {
                        fg_secondary()
                    }
                })
                .on_focus(move || {
                    focused.set(true);
                    bindings.notice.set(None);
                })
                .on_blur(move || focused.set(false))
                .on_change(move |val: &SharedString| {
                    bindings.record_shortcut(controls_rec.as_ref(), action, val.as_ref(), apple);
                }),
        )
        .child(when(is_custom, move || {
            let c = controls.clone();
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .w(move || scaled_px(20.0))
                .h(move || scaled_px(20.0))
                .accessibility_label(tr_opt("恢复默认快捷键", "Reset shortcut to default"))
                .tooltip(label_tip("恢复默认", "Reset shortcut"))
                .on_press(move || bindings.reset_shortcut(c.as_ref(), action))
                .child(
                    text("↺")
                        .text_size(move || scaled_px(TEXT_XS))
                        .text_color(fg_muted()),
                )
        }))
}

fn readonly_shortcut_badges(keys: &'static [&'static str], apple: bool) -> impl IntoElement {
    keys.iter().enumerate().fold(
        view().flex_row().items_center().gap_1().flex_shrink_0(),
        |row, (idx, spec)| {
            let row = if idx > 0 {
                row.child(text("/").text_size(px(TEXT_XS)).text_color(fg_muted()))
            } else {
                row
            };
            row.child(keycap_badge(format_shortcut_badge(spec, apple)))
        },
    )
}

fn keycap_badge(label: String) -> impl IntoElement {
    mono(label)
        .text_size(px(TEXT_XS))
        .px_1p5()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border_control())
        .bg(bg_control())
        .text_color(fg_secondary())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_shortcut_specs_parse_cleanly_on_apple_and_non_apple() {
        assert!(!SHORTCUT_SECTIONS.is_empty());
        for section in SHORTCUT_SECTIONS {
            assert!(!section.title_zh.is_empty());
            assert!(!section.title_en.is_empty());
            assert!(!section.items.is_empty());
            for item in section.items {
                assert!(!item.zh.is_empty());
                assert!(!item.en.is_empty());
                assert!(!item.keys.is_empty());
                for &spec in item.keys {
                    let apple_ks = Keystroke::parse_with(spec, true).unwrap_or_else(|e| {
                        panic!("apple keystroke parse failed for `{spec}`: {e}")
                    });
                    let other_ks = Keystroke::parse_with(spec, false).unwrap_or_else(|e| {
                        panic!("non-apple keystroke parse failed for `{spec}`: {e}")
                    });
                    for os in [nsh_core::platform::Os::MacOs, nsh_core::platform::Os::Ios] {
                        assert!(
                            apple_ks.reserved(os).is_none(),
                            "shortcut `{spec}` is reserved on {os:?}: {:?}",
                            apple_ks.reserved(os)
                        );
                    }
                    for os in [
                        nsh_core::platform::Os::Linux,
                        nsh_core::platform::Os::Windows,
                        nsh_core::platform::Os::Android,
                        nsh_core::platform::Os::Web,
                    ] {
                        assert!(
                            other_ks.reserved(os).is_none(),
                            "shortcut `{spec}` is reserved on {os:?}: {:?}",
                            other_ks.reserved(os)
                        );
                    }
                    assert!(!format_shortcut_badge(spec, true).is_empty());
                    assert!(!format_shortcut_badge(spec, false).is_empty());
                }
            }
        }
    }

    #[test]
    fn format_shortcut_badge_formats_platform_labels() {
        assert_eq!(format_shortcut_badge("shift+/", true), "?");
        assert_eq!(format_shortcut_badge("shift+/", false), "?");
        assert_eq!(format_shortcut_badge("mod+/", true), "⌘/");
        assert_eq!(format_shortcut_badge("mod+/", false), "Ctrl+/");
        assert_eq!(format_shortcut_badge("mod+k", true), "⌘K");
        assert_eq!(format_shortcut_badge("mod+k", false), "Ctrl+K");
        assert_eq!(format_shortcut_badge("mod+shift+p", true), "⇧⌘P");
        assert_eq!(format_shortcut_badge("mod+shift+p", false), "Ctrl+Shift+P");
        assert_eq!(format_shortcut_badge("mod+shift+m", true), "⇧⌘M");
        assert_eq!(format_shortcut_badge("mod+shift+m", false), "Ctrl+Shift+M");
    }
}
