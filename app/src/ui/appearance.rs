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
        .child(theme_mode_segmented_control(
            prefs.theme_mode,
            move |mode| set_theme_mode(&controls, mode),
        ))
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
