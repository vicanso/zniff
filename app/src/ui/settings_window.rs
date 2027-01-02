//! Dedicated tabbed Settings window (`Cmd/Ctrl+,`): native child window on desktop, modal on wasm32.

#[allow(unused_imports)]
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SettingsTab {
    #[default]
    General,
    Certificate,
    Network,
    Security,
    Relay,
    Updates,
    License,
}

const SETTINGS_TAB_META: [(SettingsTab, &str, &str, Glyph); 7] = [
    (SettingsTab::General, "通用", "General", Glyph::Sliders),
    (
        SettingsTab::Certificate,
        "证书",
        "Certificate",
        Glyph::Badge,
    ),
    (
        SettingsTab::Network,
        "网络与上游",
        "Network & Upstream",
        Glyph::Globe,
    ),
    (SettingsTab::Security, "安全", "Security", Glyph::Shield),
    (SettingsTab::Relay, "中继", "Relay", Glyph::Prompt),
    (SettingsTab::Updates, "更新", "Updates", Glyph::Download),
    (SettingsTab::License, "许可证", "License", Glyph::Star),
];

impl SettingsTab {
    pub(crate) const ALL: [Self; 7] = [
        Self::General,
        Self::Certificate,
        Self::Network,
        Self::Security,
        Self::Relay,
        Self::Updates,
        Self::License,
    ];

    pub(crate) fn label(self) -> (&'static str, &'static str) {
        let (_, zh, en, _) = SETTINGS_TAB_META[self as usize];
        (zh, en)
    }

    pub(crate) fn glyph(self) -> Glyph {
        SETTINGS_TAB_META[self as usize].3
    }
}

pub(crate) fn open_settings_tab(profiles: ProfileSignals, tab: SettingsTab) {
    let resolved = if tab == SettingsTab::License && !profiles.commercial_enabled.get_untracked() {
        SettingsTab::General
    } else {
        tab
    };
    profiles.settings_tab.set(resolved);
    profiles.settings_open.set(true);
}

#[derive(Clone)]
pub(crate) struct SettingsWindowProps {
    pub(crate) profiles: ProfileSignals,
    pub(crate) controls: Arc<Controls>,
    pub(crate) ca_ui: CaSignals,
    pub(crate) running: Signal<bool>,
    pub(crate) listen: Signal<String>,
    pub(crate) proxy_on: Signal<bool>,
    pub(crate) port_text: Signal<String>,
    pub(crate) listen_all: Signal<bool>,
    pub(crate) pretty: Signal<bool>,
    pub(crate) seq_builder: SeqBuilder,
    pub(crate) rows: Signal<Vec<Arc<RowLine>>>,
    pub(crate) compose: Compose,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) shown_phase: Signal<Phase>,
    pub(crate) update_state: Signal<UpdateState>,
    pub(crate) install_ca: Rc<dyn Fn()>,
    pub(crate) remove_ca: Rc<dyn Fn()>,
    pub(crate) toggle_proxy: Rc<dyn Fn()>,
}

/// Renders the Settings window as a native desktop window, or as a modal overlay on wasm32.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn settings_window(props: SettingsWindowProps) -> impl IntoElement {
    let open = props.profiles.settings_open;
    nsh_core::element::desktop::window()
        .id("settings")
        .kind(nsh_core::desktop::WindowKind::Normal)
        .parent("main")
        .default_size(Size::new(px(768.0), px(540.0)))
        .restore_bounds(true)
        .attributes(move || macos_child_window_attrs(40.0))
        .title(tr("设置 — zniff", "Settings — zniff"))
        .open(move || open.get())
        .on_open_change(move |ev| {
            if !ev.open {
                open.set(false);
            }
        })
        .content(move || {
            on_key("escape", move |_| open.set(false));
            let shortcuts = props.profiles.shortcuts;
            effect(move || {
                if let Some(spec) = shortcuts.effective_spec(ShortcutAction::OpenSettings) {
                    on_key_with(
                        &spec,
                        KeyOptions {
                            when: nsh_core::keymap::When::Always,
                            ..KeyOptions::default()
                        },
                        move |_| open.set(false),
                    );
                }
            });
            view()
                .w_full()
                .h_full()
                .bg(move || {
                    if cfg!(target_os = "macos") && !reduce_transparency() {
                        AdaptiveColor::TRANSPARENT
                    } else {
                        bg_canvas()
                    }
                })
                .child(settings_shell(props.clone(), false))
        })
}

/// Renders the Settings window as a modal overlay in the browser console (`wasm32`).
#[cfg(target_arch = "wasm32")]
pub(crate) fn settings_window(props: SettingsWindowProps) -> impl IntoElement {
    let open = props.profiles.settings_open;
    ui_modal(
        move || open.get(),
        tr_opt("设置", "Settings"),
        move || open.set(false),
    )
    .bounds(ModalBounds {
        min_w: 540.0,
        max_w: 788.0,
        margin_x: 40.0,
        min_h: 360.0,
        max_h: Some(560.0),
        margin_y: 64.0,
        ratio_w: None,
        ratio_h: None,
    })
    .fixed_body()
    .header(move || {
        ui_modal_icon_header(Glyph::Sliders, tr("设置", "Settings"), None, move || {
            open.set(false)
        })
        .into_element()
    })
    .render(move || settings_shell(props.clone(), true).into_element())
}

fn hydrate_settings_tab_state(
    tab: SettingsTab,
    controls: &Controls,
    layout_ui: Option<LayoutUiState>,
    reverse_ui: ReverseUiState,
) {
    match tab {
        SettingsTab::General => {
            if let Some(ui) = layout_ui {
                ensure_custom_layouts_loaded(ui);
            }
        }
        SettingsTab::Network => hydrate_reverse_on_mount(reverse_ui, controls),
        SettingsTab::Certificate
        | SettingsTab::Security
        | SettingsTab::Relay
        | SettingsTab::Updates
        | SettingsTab::License => {}
    }
}

fn resolve_visible_settings_tab(tab: SettingsTab, commercial_enabled: bool) -> SettingsTab {
    if tab == SettingsTab::License && !commercial_enabled {
        SettingsTab::General
    } else {
        tab
    }
}

fn settings_header_bar(
    tab: Signal<SettingsTab>,
    commercial: Signal<bool>,
    is_modal: bool,
) -> AnyElement {
    let langs = ui_langs();
    let header_title = apply_type_role(
        text(move || -> SharedString {
            let (zh, en) = resolve_visible_settings_tab(tab.get(), commercial.get()).label();
            t(ui_lang(langs), zh, en).into()
        }),
        TypeRole::Title,
    )
    .text_color(fg_primary());
    if is_modal {
        view()
            .w_full()
            .min_h(px(40.0))
            .px_4()
            .py_2p5()
            .flex_row()
            .items_center()
            .border_b_1()
            .border_b_color(border_subtle())
            .child(header_title)
            .into_element()
    } else {
        nsh_base::title_bar()
            .w_full()
            .min_h(px(40.0))
            .border_b_1()
            .border_b_color(border_subtle())
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .px_4()
                    .py_2p5()
                    .flex_row()
                    .items_center()
                    .child(header_title),
            )
            .into_element()
    }
}

pub(crate) fn settings_shell(props: SettingsWindowProps, is_modal: bool) -> impl IntoElement {
    let tab = props.profiles.settings_tab;
    let commercial = props.profiles.commercial_enabled;
    let layout_ui = use_context::<LayoutUiState>();
    let reverse_ui = use_context::<ReverseUiState>().unwrap_or_else(|| {
        let state = init_reverse_ui_state();
        provide_context(state);
        state
    });
    let initial_tab = resolve_visible_settings_tab(tab.get_untracked(), commercial.get_untracked());
    if tab.get_untracked() != initial_tab {
        tab.set(initial_tab);
    }
    hydrate_settings_tab_state(initial_tab, &props.controls, layout_ui, reverse_ui);
    let content_scroll = element_ref();
    effect(move || {
        let cur = tab.get();
        if cur == SettingsTab::License && !commercial.get() {
            tab.set(SettingsTab::General);
            return;
        }
        content_scroll.scroll_to_offset(px(0.0), false);
    });
    let sidebar_col = apply_macos_window_material(
        view()
            .w(px(196.0))
            .h_full()
            .flex_shrink_0()
            .flex_col()
            .border_r_1()
            .border_r_color(border_subtle()),
        nsh_core::MacOsBackdropMaterial::Sidebar,
        bg_sidebar(),
    )
    .child(when(
        move || !is_modal && desktop_has_left_window_controls(),
        || nsh_base::title_bar().w_full().min_h(px(36.0)),
    ))
    .child(settings_sidebar(
        tab,
        commercial,
        props.controls.clone(),
        layout_ui,
        reverse_ui,
    ));
    let header_bar = settings_header_bar(tab, commercial, is_modal);
    view()
        .w_full()
        .h_full()
        .flex_row()
        .overflow_hidden()
        .child(sidebar_col)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_col()
                .bg(bg_canvas())
                .child(header_bar)
                .child(
                    view().flex_1().min_h(px(0.0)).w_full().child(
                        scroll()
                            .element_ref(&content_scroll)
                            .w_full()
                            .h_full()
                            .child(
                                uncull_nested_scroll(view())
                                    .w_full()
                                    .p_4()
                                    .gap_3()
                                    .flex_col()
                                    .child(dynamic(move || {
                                        let p = props.clone();
                                        let cur = resolve_visible_settings_tab(
                                            tab.get(),
                                            commercial.get(),
                                        );
                                        Some(match cur {
                                            SettingsTab::General => {
                                                settings_general_tab(p).into_element()
                                            }
                                            SettingsTab::Certificate => {
                                                settings_certificate_tab(p).into_element()
                                            }
                                            SettingsTab::Network => {
                                                settings_network_tab(p).into_element()
                                            }
                                            SettingsTab::Security => {
                                                settings_security_tab(p, is_modal).into_element()
                                            }
                                            SettingsTab::Relay => {
                                                settings_relay_tab(p).into_element()
                                            }
                                            SettingsTab::Updates => {
                                                settings_updates_tab(p).into_element()
                                            }
                                            SettingsTab::License => {
                                                settings_license_tab(p).into_element()
                                            }
                                        })
                                    })),
                            ),
                    ),
                ),
        )
}

fn settings_tab_button(
    item: SettingsTab,
    item_ref: ElementRef,
    active_tab: Signal<SettingsTab>,
    controls: Arc<Controls>,
    layout_ui: Option<LayoutUiState>,
    reverse_ui: ReverseUiState,
) -> impl IntoElement {
    let (zh, en) = item.label();
    let icon = item.glyph();
    let active = move || active_tab.get() == item;
    view().w_full().element_ref(&item_ref).child(
        tab()
            .selected(active)
            .on_press(move |_: &()| {
                hydrate_settings_tab_state(item, &controls, layout_ui, reverse_ui);
                active_tab.set(item);
            })
            .w_full()
            .h(move || scaled_px(ControlSize::Md.height()))
            .px_2p5()
            .gap_2()
            .rounded(px(RADIUS_MD))
            .flex_row()
            .items_center()
            .bg(AdaptiveColor::TRANSPARENT)
            .hover(move |s| {
                s.bg(move || {
                    if active() {
                        AdaptiveColor::TRANSPARENT
                    } else {
                        bg_control_hover()
                    }
                })
            })
            .active(|s| {
                s.bg(bg_control_active()).scale(move || {
                    if reduce_motion() {
                        1.0_f32
                    } else {
                        PRESS_SCALE
                    }
                })
            })
            .transition()
            .duration(move || motion_ms(MOTION_PRESS_MS))
            .ease_out()
            .focus_visible(apply_focus_ring)
            .child(glyph_px(
                14.0,
                move || icon,
                move || color(ui_pick(active(), accent_blue_text(), fg_secondary())),
            ))
            .child(
                control_text(tr(zh, en))
                    .flex_1()
                    .text_color(move || ui_pick(active(), accent_blue_text(), fg_secondary())),
            ),
    )
}

fn settings_sidebar(
    active_tab: Signal<SettingsTab>,
    commercial_enabled: Signal<bool>,
    controls: Arc<Controls>,
    layout_ui: Option<LayoutUiState>,
    reverse_ui: ReverseUiState,
) -> impl IntoElement {
    let tab_refs: Vec<(SettingsTab, ElementRef)> = SettingsTab::ALL
        .into_iter()
        .map(|item| (item, element_ref()))
        .collect();
    let lookup = tab_refs.clone();
    let target_ref = move || {
        let cur = resolve_visible_settings_tab(active_tab.get(), commercial_enabled.get());
        lookup
            .iter()
            .find(|(item, _)| *item == cur)
            .map(|(_, r)| *r)
    };
    tabs()
        .orientation(Axis::Vertical)
        .accessibility_label(tr_opt("设置分组", "Settings sections"))
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .p_2p5()
        .gap_0p5()
        .flex_col()
        .child(ui_sliding_indicator(target_ref, SegmentedTone::Nav))
        .children(tab_refs.into_iter().map(move |(item, item_ref)| {
            let c = controls.clone();
            if item == SettingsTab::License {
                when(
                    move || commercial_enabled.get(),
                    move || {
                        settings_tab_button(
                            item,
                            item_ref,
                            active_tab,
                            c.clone(),
                            layout_ui,
                            reverse_ui,
                        )
                    },
                )
                .into_element()
            } else {
                settings_tab_button(item, item_ref, active_tab, c, layout_ui, reverse_ui)
                    .into_element()
            }
        }))
}

fn set_max_body_mb(controls: &Controls, max_body_mb: Signal<u8>, mb: u8) {
    let applied = controls.hub.set_max_body_mb(mb);
    if max_body_mb.get_untracked() != applied {
        max_body_mb.set(applied);
    }
    save_config_or_notify(controls, PrefName::MaxBodySize, |cfg| {
        cfg.max_body_mb = applied;
    });
}

fn settings_max_body_row(max_body_mb: Signal<u8>, controls: Arc<Controls>) -> impl IntoElement {
    let options: [(u8, &'static str, ElementRef); 5] = [
        (1, "1 MB", element_ref()),
        (2, "2 MB", element_ref()),
        (4, "4 MB", element_ref()),
        (8, "8 MB", element_ref()),
        (16, "16 MB", element_ref()),
    ];
    let lookup: Vec<(u8, ElementRef)> = options.iter().map(|(mb, _, r)| (*mb, *r)).collect();
    let target_ref = move || {
        let cur = config::clamp_max_body_mb(max_body_mb.get());
        lookup.iter().find(|(mb, _)| *mb == cur).map(|(_, r)| *r)
    };
    view()
        .w_full()
        .px_2p5()
        .py_1()
        .gap_1()
        .flex_col()
        .child(
            ui_row_between()
                .child(control_text(tr("单条正文上限", "Max body size")).text_color(fg_secondary()))
                .child(
                    ui_segmented_radio_track(tr_opt("单条正文上限", "Max body size"))
                        .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
                        .children(options.into_iter().map(move |(mb, label, item_ref)| {
                            let c = controls.clone();
                            let checked =
                                move || config::clamp_max_body_mb(max_body_mb.get()) == mb;
                            ui_tracked_radio(
                                item_ref,
                                checked,
                                Some(label.into()),
                                move || set_max_body_mb(&c, max_body_mb, mb),
                                compact_control_text(label, TEXT_XS)
                                    .tabular_nums()
                                    .text_color(move || {
                                        ui_pick(checked(), accent_blue_text(), fg_secondary())
                                    }),
                            )
                        })),
                ),
        )
        .child(
            text(tr(
                "单条请求或响应抓取、断点及规则改写上限，支持 1–16 MB（默认 1 MB）。",
                "Per-direction capture, breakpoint, and rule rewrite cap: 1–16 MB (default 1 MB).",
            ))
            .text_size(px(TEXT_XS))
            .line_height(Points(16.0))
            .text_color(fg_muted()),
        )
}

fn general_reading_card(
    controls: Arc<Controls>,
    pretty: Signal<bool>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let body = view()
        .w_full()
        .gap_1()
        .flex_col()
        .child(bool_pref_row(
            "默认美化",
            "Pretty by default",
            pretty,
            PrefName::Pretty,
            controls.clone(),
            |cfg, next| cfg.default_pretty = next,
        ))
        .child(settings_toggle_row(
            "JSON 默认树形",
            "JSON tree by default",
            move || profiles.default_json_tree.get(),
            {
                let c = controls.clone();
                move || {
                    let next = !profiles.default_json_tree.get();
                    profiles.default_json_tree.set(next);
                    if next && !pretty.get() {
                        pretty.set(true);
                    }
                    save_config_or_notify(&c, PrefName::Pretty, |cfg| cfg.default_json_tree = next);
                }
            },
        ))
        .child(settings_layout_row(profiles.layout_mode, controls.clone()))
        .child(settings_max_body_row(
            profiles.max_body_mb,
            controls.clone(),
        ));
    let body = if let Some(layout_ui) = use_context::<LayoutUiState>() {
        body.child(settings_custom_layouts_section(
            layout_ui,
            profiles.layout_mode,
            controls,
        ))
    } else {
        body
    };
    settings_card("阅读与布局", "Reading & Layout", body)
}

#[cfg(not(target_arch = "wasm32"))]
fn general_tray_card(controls: Arc<Controls>, profiles: ProfileSignals) -> impl IntoElement {
    let (c_tray, c_min) = (controls.clone(), controls);
    settings_card(
        "窗口与托盘",
        "Window & Tray",
        view()
            .w_full()
            .gap_1()
            .child(settings_toggle_row(
                "启用系统托盘图标",
                "Show system tray icon",
                move || profiles.show_tray.get(),
                move || {
                    let next = !profiles.show_tray.get();
                    profiles.show_tray.set(next);
                    if !next {
                        profiles.minimize_to_tray.set(false);
                    }
                    save_config_or_notify(&c_tray, PrefName::Window, |cfg| {
                        cfg.show_tray = next;
                        if !next {
                            cfg.minimize_to_tray = false;
                        }
                    });
                },
            ))
            .child(when(
                move || profiles.show_tray.get(),
                move || {
                    bool_pref_row(
                        "关闭窗口时最小化到系统托盘",
                        "Minimize to system tray when closing window",
                        profiles.minimize_to_tray,
                        PrefName::Window,
                        c_min.clone(),
                        |cfg, next| cfg.minimize_to_tray = next,
                    )
                },
            )),
    )
}

fn settings_general_tab(props: SettingsWindowProps) -> impl IntoElement {
    let (controls, pretty, profiles) = (props.controls, props.pretty, props.profiles);
    #[cfg(not(target_arch = "wasm32"))]
    let (proxy_on, toggle_proxy, c_tray, profiles_tray) = (
        props.proxy_on,
        props.toggle_proxy,
        controls.clone(),
        profiles,
    );

    let root = view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(settings_card(
            "外观与语言",
            "Appearance & Language",
            view()
                .w_full()
                .gap_1()
                .flex_col()
                .child(menu_lang_row(controls.clone()))
                .child(menu_theme_row(controls.clone()))
                .child(menu_zoom_row(controls.clone()))
                .child(settings_reduce_transparency_row(controls.clone())),
        ))
        .child(settings_card(
            "字体与字体集",
            "Fonts & Font Sets",
            settings_font_section(controls.clone()),
        ))
        .child(general_reading_card(controls, pretty, profiles));

    let root = desktop_child!(
        root,
        settings_card(
            "系统代理",
            "System Proxy",
            settings_toggle_row(
                "自动接管系统 HTTP(S) 代理",
                "Manage system HTTP(S) proxy automatically",
                move || proxy_on.get(),
                move || (toggle_proxy)(),
            ),
        )
    );

    desktop_child!(root, general_tray_card(c_tray, profiles_tray))
}

pub(crate) fn settings_layout_row(
    layout_mode: Signal<config::LayoutMode>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let layout_ui = use_context::<LayoutUiState>();
    let (r_split, r_tb) = (element_ref(), element_ref());
    let target_ref = move || {
        if !layout_ui.is_none_or(|ui| ui.active_id.with(String::is_empty)) {
            return None;
        }
        Some(match layout_mode.get() {
            config::LayoutMode::Split => r_split,
            config::LayoutMode::TopBottom => r_tb,
        })
    };
    let options = [
        (config::LayoutMode::Split, "左右分栏", "Split", r_split),
        (
            config::LayoutMode::TopBottom,
            "上下分栏",
            "Top / Bottom",
            r_tb,
        ),
    ];
    ui_kv_row(
        tr("主界面布局", "Layout"),
        ui_segmented_radio_track(tr_opt("主界面布局", "Layout"))
            .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
            .children(options.into_iter().map(move |(mode, zh, en, item_ref)| {
                let c = controls.clone();
                let checked = move || {
                    layout_mode.get() == mode
                        && layout_ui.is_none_or(|ui| ui.active_id.with(String::is_empty))
                };
                ui_tracked_radio(
                    item_ref,
                    checked,
                    tr_opt(zh, en),
                    move || {
                        apply_builtin_layout_mode(layout_ui, layout_mode, mode, &c);
                    },
                    compact_control_text(tr(zh, en), TEXT_XS)
                        .text_color(move || ui_pick(checked(), accent_blue_text(), fg_secondary())),
                )
            })),
    )
    .h(move || scaled_px(ControlSize::Md.height()))
    .px_2p5()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn settings_tabs_cover_seven_unique_sections() {
        assert_eq!(SettingsTab::ALL.len(), 7);
        let zh: HashSet<&str> = SettingsTab::ALL.iter().map(|t| t.label().0).collect();
        let en: HashSet<&str> = SettingsTab::ALL.iter().map(|t| t.label().1).collect();
        assert_eq!(zh.len(), 7);
        assert_eq!(en.len(), 7);
        assert_eq!(SettingsTab::default(), SettingsTab::General);
    }
}
