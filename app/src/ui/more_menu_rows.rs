#[allow(unused_imports)]
use super::*;

pub(crate) fn menu_inline_pill(
    label: impl IntoReactive<SharedString>,
    active: impl Fn() -> bool + 'static + Copy,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_chip_button(ControlSize::Xs, active, label, on_press)
}

fn layout_inline_row(
    icon: impl Fn() -> Glyph + 'static,
    label: impl IntoReactive<SharedString>,
) -> View {
    ui_row()
        .h(move || control_height_px(ControlSize::Md))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .child(glyph(icon, || color(fg_secondary())))
        .child(control_text(label).flex_1().text_color(fg_secondary()))
}

fn layout_menu_row(
    icon: Glyph,
    label: impl IntoReactive<SharedString>,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_row_button(selected, on_press)
        .h(move || scaled_px(ControlSize::Sm.height()))
        .px_2p5()
        .py_0()
        .justify_start()
        .child(glyph_px(
            ControlSize::Sm.icon_size(),
            move || icon,
            move || color(ui_pick(selected(), accent_blue_text(), fg_muted())),
        ))
        .child(
            ui_sm_text(label)
                .text_color(move || ui_pick(selected(), accent_blue_text(), fg_primary())),
        )
}

fn menu_custom_layout_btn(
    open: Signal<bool>,
    ui: LayoutUiState,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let has_custom = move || !ui.active_id.with(String::is_empty);
    view()
        .flex_shrink_0()
        .tooltip(ui_tooltip(tr("自定义布局…", "Custom layouts…")))
        .child(
            ui_icon_button(ButtonVariant::Outline, ControlSize::Xs)
                .border_color(move || ui_pick(has_custom(), accent_blue_border(), border_control()))
                .bg(move || ui_pick(has_custom(), accent_blue_soft(), bg_control()))
                .hover(move |s| {
                    s.bg(move || {
                        ui_pick(has_custom(), accent_blue_soft_hover(), bg_control_hover())
                    })
                })
                .accessibility_label(tr_opt("自定义布局…", "Custom layouts…"))
                .on_press(move || {
                    open.set(false);
                    let cur = ui.active_id.get_untracked();
                    open_custom_layout_in_editor(ui, (!cur.is_empty()).then_some(cur).as_deref());
                    open_settings_tab(profiles, SettingsTab::General);
                })
                .child(glyph_px(
                    12.0,
                    || Glyph::RuleRewrite,
                    move || color(ui_pick(has_custom(), accent_blue_text(), fg_secondary())),
                )),
        )
}

fn custom_layout_rows(
    ui: LayoutUiState,
    open: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    when(
        move || !ui.custom_layouts.with(Vec::is_empty),
        move || {
            let c = controls.clone();
            ui_col().w_full().gap_0p5().child(each(
                move || ui.custom_layouts.get(),
                |item| (item.id.clone(), item.label.clone()),
                move |item, _| {
                    let (item_id, label) =
                        item.with_untracked(|it| (it.id.clone(), it.label.clone()));
                    let c = c.clone();
                    layout_menu_row(
                        Glyph::Columns,
                        label.clone(),
                        move || item.with(|it| ui.active_id.with(|cur| *cur == it.id)),
                        move || {
                            open.set(false);
                            select_custom_layout(ui, &item_id, &c);
                        },
                    )
                    .accessibility_label(Some(SharedString::from(label)))
                },
            ))
        },
    )
}

/// View / Layout switcher section rendered inside the `More` menu.
pub(crate) fn menu_layout_section(
    open: Signal<bool>,
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> View {
    let layout_ui = use_context::<LayoutUiState>();
    let layout_mode = profiles.layout_mode;
    let current_icon = move || {
        if layout_ui.is_some_and(|ui| !ui.active_id.with(String::is_empty)) {
            return Glyph::Columns;
        }
        match layout_mode.get() {
            config::LayoutMode::Split => Glyph::LayoutSplit,
            config::LayoutMode::TopBottom => Glyph::LayoutTopBottom,
        }
    };
    let is_split = move || {
        layout_mode.get() == config::LayoutMode::Split
            && layout_ui.is_none_or(|ui| ui.active_id.with(String::is_empty))
    };
    let is_tb = move || {
        layout_mode.get() == config::LayoutMode::TopBottom
            && layout_ui.is_none_or(|ui| ui.active_id.with(String::is_empty))
    };
    let (split_c, tb_c) = (controls.clone(), controls.clone());
    let mut pills = pills_row()
        .child(
            menu_inline_pill(tr("左右", "Split"), is_split, move || {
                open.set(false);
                apply_builtin_layout_mode(
                    layout_ui,
                    layout_mode,
                    config::LayoutMode::Split,
                    &split_c,
                );
            })
            .accessibility_label(tr_opt("左右分栏", "Left / Right split")),
        )
        .child(
            menu_inline_pill(tr("上下", "Top / Bottom"), is_tb, move || {
                open.set(false);
                apply_builtin_layout_mode(
                    layout_ui,
                    layout_mode,
                    config::LayoutMode::TopBottom,
                    &tb_c,
                );
            })
            .accessibility_label(tr_opt("上下分栏", "Top / Bottom split")),
        );
    if let Some(ui) = layout_ui {
        pills = pills.child(menu_custom_layout_btn(open, ui, profiles));
    }
    let section = ui_col()
        .w_full()
        .gap_0p5()
        .child(ui_menu_group_label("视图", "View"))
        .child(layout_inline_row(current_icon, tr("分栏布局", "Layout")).child(pills));
    if let Some(ui) = layout_ui {
        section.child(custom_layout_rows(ui, open, controls))
    } else {
        section
    }
}

pub(crate) fn menu_rule() -> impl IntoElement {
    menu_separator().h(px(1.0)).mx(px(6.0)).bg(border_strong())
}

fn pills_row() -> View {
    ui_row().gap_1()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn menu_import_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let (har_ctrl, rules_ctrl) = (controls.clone(), controls);
    ui_menu_inline_row(Glyph::Download, tr("导入", "Import")).child(
        pills_row()
            .child(ui_action_pill(
                open,
                tr("打开会话…", "Open session…"),
                move || open_session_file(har_ctrl.clone()),
            ))
            .child(ui_action_pill(
                open,
                tr("规则迁移", "Rules"),
                move || prompt_import_migration(rules_ctrl.clone(), profiles),
            )),
    )
}

pub(crate) fn menu_export_row(
    open: Signal<bool>,
    export_har: impl Fn() + 'static,
    controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    filter: Signal<String>,
) -> impl IntoElement {
    let langs = ui_langs();
    let profiles = use_context::<ProfileSignals>();
    let (pcap_ctrl, html_ctrl, save_ctrl) = (controls.clone(), controls.clone(), controls);
    ui_menu_inline_row(Glyph::Download, tr("导出", "Export"))
        .child(when(
            move || !filter.get().is_empty(),
            move || {
                ui_mono_xs(move || SharedString::from(rows.with(Vec::len).to_string()))
                    .tabular_nums()
                    .flex_shrink_0()
                    .text_color(fg_muted())
            },
        ))
        .child(
            pills_row()
                .child(ui_action_pill(open, "HAR", export_har))
                .child(ui_action_pill(open, "PCAP", move || {
                    export_pcap_file(pcap_ctrl.clone(), profiles, &filter.get());
                }))
                .child(ui_action_pill(open, "HTML", move || {
                    export_html_file(html_ctrl.clone(), &filter.get(), ui_lang(langs) == Lang::Zh);
                }))
                .child(
                    view()
                        .tooltip(label_tip(
                            "保存当前会话完整快照（含星标、备注、标记、颜色、连接信息与规则命中）",
                            "Save lossless session snapshot (pins, comments, markers, colors, conn info & rule hits)",
                        ))
                        .child(ui_action_pill(
                            open,
                            tr("保存会话…", "Save session…"),
                            move || save_session_file(save_ctrl.clone()),
                        )),
                ),
        )
}

pub(crate) fn menu_openapi_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    filter: Signal<String>,
) -> impl IntoElement {
    let profiles = use_context::<ProfileSignals>();
    let pills =
        [("JSON", false), ("YAML", true)]
            .into_iter()
            .fold(pills_row(), |row, (lbl, yaml)| {
                let ctrl = controls.clone();
                row.child(ui_action_pill(open, lbl, move || {
                    export_openapi_file(ctrl.clone(), profiles, &filter.get(), yaml)
                }))
            });
    let pills = desktop_child!(
        pills,
        ui_action_pill(open, tr("复制", "Copy"), move || copy_openapi_yaml(
            &controls,
            profiles,
            &filter.get()
        ))
    );
    ui_menu_inline_row(Glyph::Badge, "OpenAPI").child(pills)
}

pub(crate) fn menu_collections_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    filter: Signal<String>,
) -> impl IntoElement {
    let formats = [
        ("Postman", collections::CollectionFormat::Postman),
        ("Bruno", collections::CollectionFormat::Bruno),
        (".http", collections::CollectionFormat::Http),
    ];
    let pills = formats.into_iter().fold(pills_row(), |row, (name, fmt)| {
        let ctrl = controls.clone();
        row.child(ui_action_pill(open, name, move || {
            export_collection_file(ctrl.clone(), &filter.get(), fmt);
        }))
    });
    ui_menu_inline_row(Glyph::Download, tr("集合", "Collection")).child(pills)
}

pub(crate) fn menu_redact_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    rows: Signal<Vec<Arc<RowLine>>>,
    seq_builder: SeqBuilder,
    compose: Compose,
    selected: Signal<Option<u64>>,
    shown_phase: Signal<Phase>,
) -> impl IntoElement {
    let marked = move || seq_builder.redact_export.get();
    let toggle_ctrl = controls.clone();
    ui_row()
        .h(px(ControlSize::Md.height()))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .child(
            checkbox()
                .checked(marked)
                .flex_1()
                .h_full()
                .flex_row()
                .items_center()
                .gap_2()
                .rounded(px(RADIUS_SM))
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(tr_opt("导出/分享脱敏", "Redact exports"))
                .on_change(move |next: &bool| {
                    let next = *next;
                    seq_builder.redact_export.set(next);
                    *toggle_ctrl
                        .redact_export
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = next;
                    ui_save_pref(&toggle_ctrl, PrefName::Redact, |cfg| {
                        cfg.redact_export = next
                    });
                })
                .indicator_style(|s| {
                    s.w(px(14.0))
                        .h(px(14.0))
                        .flex_shrink_0()
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_SM))
                        .border_1()
                        .border_color(border_control())
                        .bg(bg_card())
                        .checked(|c| c.border_color(accent_blue()).bg(accent_blue()))
                })
                .indicator(when(marked, move || {
                    glyph_px(9.0, || Glyph::Check, || color(fg_on_accent()))
                }))
                .child(
                    control_text(tr("导出/分享脱敏", "Redact exports"))
                        .text_color(move || ui_pick(marked(), accent_blue_text(), fg_secondary())),
                ),
        )
        .child(menu_inline_pill(
            tr("预览", "Preview"),
            move || seq_builder.redact_open.get(),
            move || {
                open.set(false);
                begin_redact_preview(&controls, rows, seq_builder, compose, selected, shown_phase);
            },
        ))
}

fn menu_share_relay_btn(open: Signal<bool>, profiles: ProfileSignals) -> impl IntoElement {
    let has_relay = move || !profiles.relay_url.get().trim().is_empty();
    view()
        .flex_shrink_0()
        .tooltip(ui_tooltip(tr("配置中继服务器", "Configure relay server")))
        .child(
            ui_icon_button(ButtonVariant::Outline, ControlSize::Xs)
                .border_color(move || ui_pick(has_relay(), accent_blue_border(), border_control()))
                .bg(move || ui_pick(has_relay(), accent_blue_soft(), bg_control()))
                .hover(move |s| {
                    s.bg(move || ui_pick(has_relay(), accent_blue_soft_hover(), bg_control_hover()))
                })
                .accessibility_label(tr_opt("配置中继服务器", "Configure relay server"))
                .on_press(move || {
                    open.set(false);
                    open_settings_tab(profiles, SettingsTab::Relay);
                })
                .child(glyph_px(
                    12.0,
                    || Glyph::Sliders,
                    move || color(ui_pick(has_relay(), accent_blue_text(), fg_secondary())),
                )),
        )
}

pub(crate) fn menu_share_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    filter: Signal<String>,
    share_id: Signal<String>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let stop_ctrl = controls.clone();
    let pills = [(15_u64, "15m"), (60, "1h"), (480, "8h")]
        .into_iter()
        .fold(pills_row(), |row, (mins, label)| {
            let ctrl = controls.clone();
            row.child(ui_action_pill(open, label, move || {
                begin_share(&ctrl, mins, &filter.get(), share_id);
            }))
        })
        .child(when(
            move || !share_id.get().is_empty(),
            move || {
                let ctrl = stop_ctrl.clone();
                ui_button(ButtonVariant::Outline, ControlSize::Xs)
                    .px_2()
                    .border_color(status_err_fg())
                    .bg(status_err_bg())
                    .hover(|s| s.bg(status_err_bg_hover()))
                    .accessibility_label(tr_opt("停止", "Stop"))
                    .on_press(move || {
                        open.set(false);
                        end_share(&ctrl, share_id);
                    })
                    .child(
                        compact_control_text(tr("停止", "Stop"), TEXT_XS)
                            .text_color(status_err_fg()),
                    )
            },
        ))
        .child(menu_share_relay_btn(open, profiles));
    ui_menu_inline_row(Glyph::Prompt, tr("实时分享", "Live share")).child(pills)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn selected_browser_start_url(
    controls: &Controls,
    selected_id: Option<u64>,
) -> Option<String> {
    let id = selected_id?;
    controls.hub.with_session(|session| {
        let flow = session.get(id)?;
        if flow.protocol == session::Protocol::Tunnel {
            return None;
        }
        let scheme = if flow.url.starts_with("https://") {
            "https"
        } else if flow.url.starts_with("http://") {
            "http"
        } else {
            return None;
        };
        let host = flow.host.trim();
        (!host.is_empty()).then(|| format!("{scheme}://{host}"))
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn menu_quick_launch_row(
    open: Signal<bool>,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let (browser_c, term_c, adb_c) = (controls.clone(), controls.clone(), controls);
    ui_menu_inline_row(Glyph::Globe, tr("免配抓包", "Launch")).child(
        pills_row()
            .child(ui_action_pill(
                open,
                tr("浏览器", "Browser"),
                move || {
                    let url = selected_browser_start_url(&browser_c, selected.get());
                    launch_browser_action(browser_c.clone(), url);
                },
            ))
            .child(ui_action_pill(open, tr("终端", "Term"), move || {
                launch_terminal_action(term_c.clone());
            }))
            .child(menu_inline_pill(
                move || {
                    let _ = open.get();
                    let count = launcher::configured_adb_count();
                    SharedString::from(if count > 0 {
                        format!("ADB · {count}")
                    } else {
                        "ADB".to_string()
                    })
                },
                move || {
                    let _ = open.get();
                    launcher::configured_adb_count() > 0
                },
                move || {
                    open.set(false);
                    toggle_adb_action(adb_c.clone());
                },
            )),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn menu_copy_config_row(
    open: Signal<bool>,
    copy_env: impl Fn() + 'static,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ui_menu_inline_row(Glyph::Prompt, tr("复制配置", "Copy config")).child(
        pills_row()
            .child(ui_action_pill(open, tr("代理环境", "Proxy env"), copy_env))
            .child(ui_action_pill(open, "MCP", move || {
                copy_mcp_config(&controls)
            })),
    )
}

pub(crate) fn menu_lang_row(controls: Arc<Controls>) -> impl IntoElement {
    let langs = ui_langs();
    let set_lang = move |choice: Option<Lang>, ctrl: Arc<Controls>| {
        langs.set(choice);
        if let Err(err) = store_lang_pref(choice) {
            set_status(
                &ctrl,
                StatusMsg::PrefUnsaved {
                    name: PrefName::Language,
                    err: err.to_string(),
                },
            );
        }
    };
    let choices: [(Option<Lang>, SharedString, Arc<Controls>); 3] = [
        (
            None,
            SharedString::from(tr("系统", "Auto")()),
            controls.clone(),
        ),
        (Some(Lang::Zh), "中文".into(), controls.clone()),
        (Some(Lang::En), "EN".into(), controls),
    ];
    let group = choices.into_iter().fold(
        radio_group()
            .axis(Some(Axis::Horizontal))
            .flex_row()
            .items_center()
            .gap_1()
            .accessibility_label(tr_opt("界面语言", "Language")),
        |g, (opt, lbl, c)| {
            let label = move || match opt {
                None => tr("系统", "Auto")().into(),
                Some(_) => lbl.clone(),
            };
            g.child(ui_radio_pill(
                label,
                move || langs.get() == opt,
                move || set_lang(opt, c.clone()),
            ))
        },
    );
    ui_row()
        .h(px(ControlSize::Md.height()))
        .px_2p5()
        .gap_2()
        .rounded(px(RADIUS_MD))
        .child(
            control_text(tr("界面语言", "Language"))
                .flex_1()
                .text_color(fg_secondary()),
        )
        .child(group)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn cert_menu_row(
    ca_ui: CaSignals,
    install: Rc<impl Fn() + 'static>,
    remove: Rc<impl Fn() + 'static>,
    switch_builtin: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    ui_row()
        .h(px(ControlSize::Md.height()))
        .px_2p5()
        .gap_2()
        .child(glyph(|| Glyph::Badge, || color(fg_secondary())))
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_1p5()
                .child(ui_status_dot(move || match ca_ui.status.get() {
                    ca::CaStatus::Trusted => status_ok_fg(),
                    _ => status_warn_fg(),
                }))
                .child(
                    control_text(move || -> SharedString {
                        let lang = ui_lang(langs);
                        if let Some(ext) = ca_ui.active_external.get() {
                            return format!(
                                "{}{}",
                                t(lang, "证书：已复用 ", "CA: reusing "),
                                ext.tool_name
                            )
                            .into();
                        }
                        match ca_ui.status.get() {
                            ca::CaStatus::Trusted => t(lang, "证书：已信任", "CA: trusted").into(),
                            ca::CaStatus::InstalledUntrusted => {
                                t(lang, "证书：未信任", "CA: untrusted").into()
                            }
                            ca::CaStatus::NotInstalled => {
                                t(lang, "证书：未安装", "CA: not installed").into()
                            }
                        }
                    })
                    .text_color(move || {
                        let untrusted = ca_ui.active_external.get().is_none()
                            && ca_ui.status.get() == ca::CaStatus::InstalledUntrusted;
                        ui_pick(untrusted, status_warn_fg(), fg_secondary())
                    }),
                ),
        )
        .child(cert_menu_row_actions(
            ca_ui,
            install,
            remove,
            switch_builtin,
        ))
}

#[cfg(not(target_arch = "wasm32"))]
fn cert_remove_or_install(
    ca_ui: CaSignals,
    confirm_remove: Signal<bool>,
    install: Rc<impl Fn() + 'static>,
    remove: Rc<impl Fn() + 'static>,
) -> impl IntoElement {
    when(
        move || ca_ui.status.get().is_installed(),
        move || {
            let remove = remove.clone();
            when(
                move || confirm_remove.get(),
                move || {
                    let remove = remove.clone();
                    ui_button(ButtonVariant::Danger, ControlSize::Xs)
                        .px_2()
                        .on_press(move || {
                            confirm_remove.set(false);
                            remove.as_ref()();
                        })
                        .child(
                            compact_control_text(tr("确认移除？", "Remove CA?"), TEXT_XS)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg_on_accent()),
                        )
                },
            )
            .otherwise(move || {
                menu_inline_pill(
                    tr("移除", "Remove"),
                    || false,
                    move || confirm_remove.set(true),
                )
            })
        },
    )
    .otherwise(move || {
        confirm_remove.set(false);
        let install = install.clone();
        menu_inline_pill(tr("安装", "Install"), || true, move || install.as_ref()())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn cert_menu_row_actions(
    ca_ui: CaSignals,
    install: Rc<impl Fn() + 'static>,
    remove: Rc<impl Fn() + 'static>,
    switch_builtin: impl Fn() + 'static,
) -> impl IntoElement {
    let switch_cb = Rc::new(switch_builtin);
    let (install_u, install_f) = (install.clone(), install);
    let confirm_remove = signal(false);

    when(
        move || ca_ui.active_external.get().is_some(),
        move || {
            confirm_remove.set(false);
            let cb = Rc::clone(&switch_cb);
            menu_inline_pill(
                tr("切回 zniff", "Use zniff"),
                || false,
                move || cb.as_ref()(),
            )
        },
    )
    .otherwise(move || {
        let (install_u, install_f, remove) = (install_u.clone(), install_f.clone(), remove.clone());
        pills_row()
            .child(when(
                move || ca_ui.status.get() == ca::CaStatus::InstalledUntrusted,
                move || {
                    let install = install_u.clone();
                    menu_inline_pill(
                        tr("信任", "Trust"),
                        || true,
                        move || {
                            confirm_remove.set(false);
                            install.as_ref()();
                        },
                    )
                },
            ))
            .child(cert_remove_or_install(
                ca_ui,
                confirm_remove,
                install_f,
                remove,
            ))
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn external_ca_menu_row(
    open: Option<Signal<bool>>,
    ca_ui: CaSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    when(
        move || ca_ui.detected_external.with(|items| !items.is_empty()),
        move || {
            let pills = external_ca::ExternalCaKind::ALL
                .into_iter()
                .fold(ui_row().flex_wrap().gap_1(), |row, kind| {
                    row.child(external_ca_pill(open, ca_ui, controls.clone(), kind))
                });
            ui_row()
                .min_h(px(ControlSize::Md.height()))
                .px_2p5()
                .py_1()
                .gap_2()
                .child(glyph(|| Glyph::Sliders, || color(fg_secondary())))
                .child(ui_sm_text(tr("复用本机证书", "Reuse local CA")).text_color(fg_secondary()))
                .child(pills)
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn external_ca_pill(
    open: Option<Signal<bool>>,
    ca_ui: CaSignals,
    controls: Arc<Controls>,
    kind: external_ca::ExternalCaKind,
) -> impl IntoElement {
    let (id, label) = (kind.id(), kind.tool_name());
    when(
        move || {
            ca_ui
                .detected_external
                .with(|items| items.iter().any(|i| i.id == id))
        },
        move || {
            let ctrl = controls.clone();
            let is_active = move || {
                ca_ui
                    .active_external
                    .with(|c| c.as_ref().is_some_and(|i| i.id == id))
            };
            menu_inline_pill(label, is_active, move || {
                if let Some(menu_open) = open {
                    menu_open.set(false);
                }
                if is_active() {
                    use_builtin_ca(ctrl.clone());
                } else {
                    use_external_ca(ctrl.clone(), id.to_string());
                }
            })
        },
    )
}

fn primary_palette(danger: bool) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    ui_pick(
        danger,
        (
            danger_button_bg(),
            danger_button_hover(),
            danger_button_active(),
        ),
        (accent_blue(), accent_blue_hover(), accent_blue_active()),
    )
}

pub(crate) fn primary_button(
    label: impl IntoReactive<SharedString>,
    danger: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    no_drag(
        ui_button(ButtonVariant::Primary, ControlSize::Sm)
            .pl(px(9.0))
            .pr(px(12.5))
            .gap(px(2.5))
            .rounded_full()
            .shadow_xs()
            .bg(move || primary_palette(danger()).0)
            .hover(move |s| s.bg(move || primary_palette(danger()).1))
            .active(move |s| s.bg(move || primary_palette(danger()).2))
            .on_press(on_press)
            .child(glyph_px(
                ControlSize::Sm.icon_size(),
                move || ui_pick(danger(), Glyph::Stop, Glyph::Play),
                || color(fg_on_accent()),
            ))
            .child(
                control_text(label)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_on_accent()),
            ),
    )
}
