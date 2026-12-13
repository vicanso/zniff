#[allow(unused_imports)]
use super::*;
#[allow(unused_imports)]
pub(crate) use zniff_ui::appearance::*;

pub(crate) fn set_theme_mode(controls: &Controls, mode: config::ThemeMode) {
    let Some(prefs) = appearance_prefs() else {
        return;
    };
    if prefs.theme_mode.get_untracked() == mode {
        return;
    }
    prefs.theme_mode.set(mode);
    save_config_or_notify(controls, PrefName::Theme, |cfg| {
        cfg.theme_mode = mode;
    });
}

pub(crate) fn set_reduce_transparency(controls: &Controls, enabled: bool) {
    let Some(prefs) = appearance_prefs() else {
        return;
    };
    if prefs.reduce_transparency.get_untracked() == enabled {
        return;
    }
    prefs.reduce_transparency.set(enabled);
    save_config_or_notify(controls, PrefName::ReduceTransparency, |cfg| {
        cfg.reduce_transparency = enabled;
    });
}

pub(crate) fn step_ui_zoom(controls: &Controls, delta: i16) {
    let Some(prefs) = appearance_prefs() else {
        return;
    };
    let current = prefs.ui_zoom.get_untracked();
    let next = next_zoom_percent(current, delta);
    if next == current {
        set_status(controls, StatusMsg::UiZoomChanged(next));
        return;
    }
    prefs.ui_zoom.set(next);
    set_status(controls, StatusMsg::UiZoomChanged(next));
    save_config_or_notify(controls, PrefName::UiZoom, |cfg| {
        cfg.ui_zoom = next;
    });
}

pub(crate) fn reset_ui_zoom(controls: &Controls) {
    let Some(prefs) = appearance_prefs() else {
        return;
    };
    let next = config::UI_ZOOM_DEFAULT;
    if prefs.ui_zoom.get_untracked() != next {
        prefs.ui_zoom.set(next);
        save_config_or_notify(controls, PrefName::UiZoom, |cfg| {
            cfg.ui_zoom = next;
        });
    }
    set_status(controls, StatusMsg::UiZoomChanged(next));
}

/// The 「主题」 row in the 「更多」 menu: `[系统][浅色][深色]`.
pub(crate) fn menu_theme_row(controls: Arc<Controls>) -> impl IntoElement {
    let Some(prefs) = appearance_prefs() else {
        return view();
    };
    let c_sys = controls.clone();
    let c_light = controls.clone();
    let c_dark = controls;
    let (r_sys, r_light, r_dark) = (element_ref(), element_ref(), element_ref());
    let target_ref = move || match prefs.theme_mode.get() {
        config::ThemeMode::System => Some(r_sys),
        config::ThemeMode::Light => Some(r_light),
        config::ThemeMode::Dark => Some(r_dark),
    };
    let is_sys = move || prefs.theme_mode.get() == config::ThemeMode::System;
    let is_light = move || prefs.theme_mode.get() == config::ThemeMode::Light;
    let is_dark = move || prefs.theme_mode.get() == config::ThemeMode::Dark;
    view()
        .h(move || scaled_px(32.0))
        .px_2p5()
        .gap_2()
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .child(
            control_text(tr("主题", "Theme"))
                .flex_1()
                .text_color(fg_secondary()),
        )
        .child(
            ui_segmented_radio_track(tr_opt("主题", "Theme"))
                .child(ui_sliding_indicator(target_ref, SegmentedTone::Accent))
                .child(ui_tracked_radio(
                    r_sys,
                    is_sys,
                    tr_opt("系统", "System"),
                    move || set_theme_mode(&c_sys, config::ThemeMode::System),
                    compact_control_text(tr("系统", "System"), TEXT_XS)
                        .text_color(move || ui_pick(is_sys(), accent_blue_text(), fg_secondary())),
                ))
                .child(ui_tracked_radio(
                    r_light,
                    is_light,
                    tr_opt("浅色", "Light"),
                    move || set_theme_mode(&c_light, config::ThemeMode::Light),
                    compact_control_text(tr("浅色", "Light"), TEXT_XS).text_color(move || {
                        ui_pick(is_light(), accent_blue_text(), fg_secondary())
                    }),
                ))
                .child(ui_tracked_radio(
                    r_dark,
                    is_dark,
                    tr_opt("深色", "Dark"),
                    move || set_theme_mode(&c_dark, config::ThemeMode::Dark),
                    compact_control_text(tr("深色", "Dark"), TEXT_XS)
                        .text_color(move || ui_pick(is_dark(), accent_blue_text(), fg_secondary())),
                )),
        )
}

/// The 「缩放」 row in the 「更多」 menu: `[-][100%][+]`.
pub(crate) fn menu_zoom_row(controls: Arc<Controls>) -> impl IntoElement {
    let Some(prefs) = appearance_prefs() else {
        return view();
    };
    let c_out = controls.clone();
    let c_reset = controls.clone();
    let c_in = controls;
    view()
        .h(px(32.0))
        .px_2p5()
        .gap_2()
        .rounded(px(6.0))
        .flex_row()
        .items_center()
        .child(
            control_text(tr("缩放", "Zoom"))
                .flex_1()
                .text_color(fg_secondary()),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(menu_inline_pill(
                    "−",
                    || false,
                    move || step_ui_zoom(&c_out, -(config::UI_ZOOM_STEP as i16)),
                ))
                .child(menu_inline_pill(
                    move || SharedString::from(format!("{}%", prefs.ui_zoom.get())),
                    move || prefs.ui_zoom.get() != config::UI_ZOOM_DEFAULT,
                    move || reset_ui_zoom(&c_reset),
                ))
                .child(menu_inline_pill(
                    "+",
                    || false,
                    move || step_ui_zoom(&c_in, config::UI_ZOOM_STEP as i16),
                )),
        )
}

/// Settings toggle row for disabling window & overlay translucency in favor of high-contrast solid surfaces.
pub(crate) fn settings_reduce_transparency_row(controls: Arc<Controls>) -> impl IntoElement {
    let Some(prefs) = appearance_prefs() else {
        return view().into_element();
    };
    ui_switch_row(
        tr("降低透明度", "Reduce transparency"),
        move || prefs.reduce_transparency.get(),
        move |next| set_reduce_transparency(&controls, next),
    )
    .into_element()
}
