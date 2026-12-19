//! Theme mode (Light / Dark / System) and UI/mono font zoom (`80%..=150%`).

#[allow(unused_imports)]
use crate::prelude::*;

use nsh_core::platform::Appearance;

#[derive(Clone, Copy)]
pub struct AppearancePrefs {
    pub theme_mode: Signal<config::ThemeMode>,
    pub ui_zoom: Signal<u16>,
    pub reduce_transparency: Signal<bool>,
}

pub fn nsh_appearance(mode: config::ThemeMode) -> Appearance {
    match mode {
        config::ThemeMode::System => Appearance::System,
        config::ThemeMode::Light => Appearance::Light,
        config::ThemeMode::Dark => Appearance::Dark,
    }
}

pub fn provide_appearance_prefs(
    theme_mode: config::ThemeMode,
    ui_zoom: u16,
    reduce_transparency: bool,
) -> AppearancePrefs {
    let prefs = AppearancePrefs {
        theme_mode: signal(theme_mode),
        ui_zoom: signal(config::clamp_ui_zoom(ui_zoom)),
        reduce_transparency: signal(reduce_transparency),
    };
    provide_context(prefs);
    effect(move || {
        set_color_scheme(nsh_appearance(prefs.theme_mode.get()));
    });
    prefs
}

pub fn appearance_prefs() -> Option<AppearancePrefs> {
    use_context::<AppearancePrefs>()
}

pub fn reduce_transparency() -> bool {
    appearance_prefs().is_some_and(|prefs| prefs.reduce_transparency.get())
}

pub fn combine_zoom_scale(ui_zoom_percent: u16, system_font_scale: f32) -> f32 {
    let app_scale = f32::from(config::clamp_ui_zoom(ui_zoom_percent)) / 100.0;
    let sys_scale = if system_font_scale.is_finite() && system_font_scale > 0.0 {
        system_font_scale.clamp(0.8, 1.5)
    } else {
        1.0
    };
    (app_scale * sys_scale).clamp(0.8, 1.6)
}

pub fn clamp_chrome_scale(scale: f32) -> f32 {
    scale.clamp(0.85, 1.15)
}

pub fn ui_zoom_scale() -> f32 {
    let zoom_pct = appearance_prefs()
        .map(|prefs| prefs.ui_zoom.get())
        .unwrap_or(config::UI_ZOOM_DEFAULT);
    let raw_sys = font_scale();
    let sys = if crate::kit::current_density().is_touch() && raw_sys.is_finite() && raw_sys > 0.0 {
        raw_sys.max(1.0)
    } else {
        raw_sys
    };
    combine_zoom_scale(zoom_pct, sys)
}

pub fn scaled_px(base: f32) -> Points {
    px((base * ui_zoom_scale() * 2.0).round() / 2.0)
}

pub fn scaled_chrome_px(base: f32) -> Points {
    let scale = clamp_chrome_scale(ui_zoom_scale());
    px((base * scale * 2.0).round() / 2.0)
}

pub fn next_zoom_percent(current: u16, delta: i16) -> u16 {
    let base = config::clamp_ui_zoom(current) as i32;
    let next = (base + i32::from(delta)).clamp(
        i32::from(config::UI_ZOOM_MIN),
        i32::from(config::UI_ZOOM_MAX),
    );
    next as u16
}

/// Reusable segmented `[System][Light][Dark]` radio selector for [`config::ThemeMode`].
pub fn theme_mode_segmented_control(
    theme_mode: Signal<config::ThemeMode>,
    on_select: impl Fn(config::ThemeMode) + Clone + 'static,
) -> impl IntoElement {
    let (r_sys, r_light, r_dark) = (element_ref(), element_ref(), element_ref());
    let target_ref = move || match theme_mode.get() {
        config::ThemeMode::System => Some(r_sys),
        config::ThemeMode::Light => Some(r_light),
        config::ThemeMode::Dark => Some(r_dark),
    };
    let modes = [
        (config::ThemeMode::System, r_sys, "系统", "System"),
        (config::ThemeMode::Light, r_light, "浅色", "Light"),
        (config::ThemeMode::Dark, r_dark, "深色", "Dark"),
    ];
    let mut track = ui_segmented_radio_track(tr_opt("主题", "Theme"))
        .style_with(|s| {
            if current_density().is_touch() {
                s.w_full()
            } else {
                s
            }
        })
        .child(when(
            || current_density().is_touch(),
            move || ui_sliding_indicator(target_ref, SegmentedTone::Card),
        ))
        .child(when(
            || !current_density().is_touch(),
            move || ui_sliding_indicator(target_ref, SegmentedTone::Accent),
        ));
    for (mode, r, zh, en) in modes {
        let on_sel = on_select.clone();
        let active = move || theme_mode.get() == mode;
        track = track.child(
            ui_tracked_radio(
                r,
                active,
                tr_opt(zh, en),
                move || on_sel(mode),
                compact_control_text(
                    tr(zh, en),
                    ui_pick(current_density().is_touch(), 13.5, TEXT_XS),
                )
                .style_with(move |s| {
                    if current_density().is_touch() {
                        s.font_weight(if active() {
                            FontWeight::SEMIBOLD
                        } else {
                            UI_WEIGHT_MEDIUM
                        })
                    } else {
                        s
                    }
                })
                .text_color(move || {
                    if current_density().is_touch() {
                        ui_pick(active(), fg_primary(), fg_muted())
                    } else {
                        ui_pick(active(), accent_blue_text(), fg_secondary())
                    }
                }),
            )
            .style_with(|s| {
                if current_density().is_touch() {
                    s.flex_1().min_w(px(0.0)).items_stretch()
                } else {
                    s
                }
            }),
        );
    }
    track
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[test]
    fn theme_mode_maps_to_nsh_appearance() {
        assert_eq!(
            nsh_appearance(config::ThemeMode::System),
            Appearance::System
        );
        assert_eq!(nsh_appearance(config::ThemeMode::Light), Appearance::Light);
        assert_eq!(nsh_appearance(config::ThemeMode::Dark), Appearance::Dark);
    }

    #[test]
    fn zoom_steps_and_clamps_within_bounds() {
        assert_eq!(next_zoom_percent(100, 10), 110);
        assert_eq!(next_zoom_percent(100, -10), 90);
        assert_eq!(next_zoom_percent(150, 10), 150);
        assert_eq!(next_zoom_percent(80, -10), 80);
        assert_eq!(next_zoom_percent(0, 10), 110);
        assert!((combine_zoom_scale(100, 1.25) - 1.25).abs() < 0.001);
        assert!((combine_zoom_scale(150, 1.5) - 1.6).abs() < 0.001);
        assert!((combine_zoom_scale(100, f32::NAN) - 1.0).abs() < 0.001);
        assert!((clamp_chrome_scale(1.5) - 1.15).abs() < 0.001);
        assert!((clamp_chrome_scale(0.8) - 0.85).abs() < 0.001);
    }
}
