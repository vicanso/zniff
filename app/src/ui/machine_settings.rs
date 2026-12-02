#[allow(unused_imports)]
use super::*;

fn save_relay_pref(controls: &Controls, f: impl FnOnce(&mut config::Config) + Send + 'static) {
    if let Err(err) = save_config(f) {
        set_status(
            controls,
            StatusMsg::PrefUnsaved {
                name: PrefName::Relay,
                err: err.to_string(),
            },
        );
    }
}

fn relay_text_field(
    label_zh: &'static str,
    label_en: &'static str,
    placeholder_zh: &'static str,
    placeholder_en: &'static str,
    sig: Signal<String>,
    controls: &Arc<Controls>,
    on_store: impl Fn(&Arc<Controls>, String) + 'static,
) -> impl IntoElement {
    let controls = controls.clone();
    config_field(
        label_zh,
        label_en,
        side_input(
            sig,
            tr(placeholder_zh, placeholder_en),
            30.0,
            false,
            move |text| {
                sig.set(text.to_string());
                on_store(&controls, text.trim().to_string());
            },
        ),
    )
}

/// Reusable machine-wide relay settings card used inside the Settings window's Relay tab.
pub(crate) fn relay_settings_card(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let relay_token_text = signal(lock_string(&controls.relay_token));
    let relay_accept_controls = controls.clone();
    view()
        .w_full()
        .gap_3()
        .flex_col()
        .child(ui_banner(
            BadgeTone::Neutral,
            text(tr(
                "以下为本机全局设置，修改后立即生效并自动保存，不随预设（Preset）切换或导出。",
                "Machine-wide settings. Applied and saved immediately, independent of presets.",
            ))
            .text_size(px(TEXT_SM))
            .text_color(fg_secondary()),
        ))
        .child(ui_group_label(tr("中继分享", "Live-share Relay")))
        .child(
            ui_card()
                .bg(bg_canvas())
                .child(relay_text_field(
                    "中继地址",
                    "Relay address",
                    "http(s)://主机:端口[/前缀]，空着只在本机分享",
                    "http(s)://host:port[/prefix], empty shares locally",
                    profiles.relay_url,
                    &controls,
                    |ctrl, stored| {
                        *ctrl.relay_url.lock().unwrap_or_else(|e| e.into_inner()) = stored.clone();
                        save_relay_pref(ctrl, move |cfg| cfg.relay_url = stored);
                    },
                ))
                .child(relay_text_field(
                    "中继密钥",
                    "Relay token",
                    "上传和接收用同一个密钥",
                    "Same secret for upload and receive",
                    relay_token_text,
                    &controls,
                    |ctrl, stored| {
                        *ctrl.relay_token.lock().unwrap_or_else(|e| e.into_inner()) =
                            stored.clone();
                        ctrl.hub.set_relay_token(&stored);
                        save_relay_pref(ctrl, move |cfg| cfg.relay_token = stored);
                    },
                ))
                .child(view().w_full().flex_row().pt_0p5().child(enable_switch(
                    profiles.relay_accept,
                    "接收中继",
                    "Accept relay",
                    move |on| {
                        relay_accept_controls.hub.set_relay_accept(on);
                        if on && !relay_accept_controls.hub.relay_token_ready() {
                            set_status(&relay_accept_controls, StatusMsg::RelayAcceptNeedToken);
                        }
                        save_relay_pref(&relay_accept_controls, move |cfg| cfg.relay_accept = on);
                    },
                ))),
        )
}

/// Modal dialog for machine-wide service & relay settings that live outside saved profiles.
pub(crate) fn machine_settings_modal(
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ui_modal(
        move || profiles.machine_settings_open.get(),
        tr_opt("中继设置", "Relay Settings"),
        move || profiles.machine_settings_open.set(false),
    )
    .width(320.0, 460.0)
    .header(move || {
        ui_modal_icon_header(
            Glyph::Sliders,
            tr("中继设置", "Relay Settings"),
            None::<AnyElement>,
            move || profiles.machine_settings_open.set(false),
        )
        .into_element()
    })
    .footer(move || {
        ui_modal_close_footer(None, "完成", "Done", move || {
            profiles.machine_settings_open.set(false);
        })
        .bg(bg_chrome())
        .into_element()
    })
    .render(move || {
        view()
            .w_full()
            .p_4()
            .flex_col()
            .child(relay_settings_card(profiles, controls.clone()))
            .into_element()
    })
}
