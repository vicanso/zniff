#[allow(unused_imports)]
use crate::prelude::*;

const RULE_MARKERS: [(char, Glyph); 5] = [
    ('⏸', Glyph::RuleBreak),
    ('⛔', Glyph::RuleBlock),
    ('↪', Glyph::RuleMap),
    ('✎', Glyph::RuleRewrite),
    ('⏱', Glyph::RuleTiming),
];

fn rule_verb_slot(verb: &str) -> Option<usize> {
    match verb {
        "" => None,
        "break" | "break-res" => Some(0),
        "block" => Some(1),
        "map-local" | "map-remote" | "replay-har" | "resolve" | "upstream" => Some(2),
        "delay" | "throttle" => Some(4),
        "ws-replace" => Some(3),
        _ => Some(3),
    }
}

/// Maps a rule verb to a compact vector icon for the traffic list and detail badges.
pub fn rule_glyph_for_verb(verb: &str) -> Glyph {
    rule_verb_slot(verb).map_or(Glyph::RuleRewrite, |slot| RULE_MARKERS[slot].1)
}

/// Converts a compact flow rule marker string (e.g. `"✎⏱"`) into ordered vector glyphs.
pub fn rule_marker_glyphs(marker: &str) -> Vec<Glyph> {
    marker
        .chars()
        .filter_map(|ch| RULE_MARKERS.iter().find(|(m, _)| *m == ch).map(|(_, g)| *g))
        .collect()
}

/// Builds a compact, deduplicated icon string (e.g. `✎`, `↪⏱`, `⏸`) for a flow row.
/// Returns an empty string when no rules matched.
pub fn rule_marker_for_flow(hits: &[session::RuleHit], fallback_summary: &str) -> String {
    let mut seen = [false; 5];
    let mut mark = |verb: &str| {
        if let Some(slot) = rule_verb_slot(verb) {
            seen[slot] = true;
        }
    };

    if !hits.is_empty() {
        for hit in hits {
            mark(&hit.verb);
        }
    } else if !fallback_summary.is_empty() {
        for token in fallback_summary.split_whitespace() {
            mark(token);
        }
    } else {
        return String::new();
    }

    RULE_MARKERS
        .iter()
        .enumerate()
        .filter_map(|(slot, (ch, _))| seen[slot].then_some(*ch))
        .collect()
}

/// Formats a compact hover summary of matched rules for the path cell's hover bubble.
pub fn rule_hover_summary(hits: &[session::RuleHit], fallback_summary: &str) -> String {
    if !hits.is_empty() {
        hits.iter()
            .map(session::RuleHit::format_badge)
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        fallback_summary.to_string()
    }
}

pub fn rule_badge_colors(verb: &str) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match verb {
        "block" => (status_err_bg(), status_err_fg(), status_err_fg()),
        "break" | "break-res" | "delay" | "throttle" => {
            (status_warn_bg(), status_warn_fg(), status_warn_fg())
        }
        _ => (accent_blue_soft(), accent_blue_border(), accent_blue_text()),
    }
}

pub fn rule_badge_chip(
    hit: session::RuleHit,
    on_focus_hit: impl Fn(session::RuleHit) + Clone + 'static,
) -> impl IntoElement {
    let (bg_col, border_col, fg_col) = rule_badge_colors(&hit.verb);
    let glyph = rule_glyph_for_verb(&hit.verb);
    let label = hit.format_badge();
    view()
        .max_w(px(220.0))
        .style_with(|s| {
            if current_density().is_touch() {
                s
            } else {
                s.overflow_hidden()
            }
        })
        .tooltip(ui_tooltip_disabled(
            || current_density().is_touch(),
            tr(
                "点击在规则编辑器中定位此规则",
                "Click to jump to this rule in editor",
            ),
        ))
        .child(
            button()
                .max_w(px(220.0))
                .h(move || {
                    if current_density().is_touch() {
                        control_height_px(ControlSize::Xs)
                    } else {
                        px(20.0)
                    }
                })
                .hit_slop(|| touch_hit_slop(control_height_px(ControlSize::Xs).0, None))
                .px(move || {
                    if current_density().is_touch() {
                        px(ControlSize::Xs.padding_x_for(Density::Touch))
                    } else {
                        px(8.0)
                    }
                })
                .py_0p5()
                .rounded(px(RADIUS_SM))
                .style_with(|s| {
                    if current_density().is_touch() {
                        s.rounded_full().border(px(0.0)).py_0()
                    } else {
                        s.border_1()
                    }
                })
                .border_color(border_col)
                .bg(bg_col)
                .flex_row()
                .items_center()
                .gap_1()
                .hover(|style| style.bg(bg_control_hover()))
                .active(|style| style.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(Some(SharedString::from(label.clone())))
                .on_press(move |_: &()| on_focus_hit(hit.clone()))
                .child(glyph_px(11.0, move || glyph, move || color(fg_col)))
                .child(
                    mono(label)
                        .number_of_lines(1)
                        .text_size(move || {
                            scaled_px(if current_density().is_touch() {
                                12.5
                            } else {
                                TEXT_XS
                            })
                        })
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .text_overflow(EllipsizeMode::Tail)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_col),
                ),
        )
}

fn detail_text_badge(label: impl IntoReactive<SharedString>) -> View {
    view()
        .max_w(px(180.0))
        .overflow_hidden()
        .px_2()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .style_with(|s| {
            if current_density().is_touch() {
                s.h(scaled_px(20.0))
                    .py_0()
                    .rounded_full()
                    .items_center()
                    .justify_center()
            } else {
                s
            }
        })
        .bg(accent_blue_soft())
        .child(
            mono(label)
                .number_of_lines(1)
                .text_size(move || {
                    scaled_px(if current_density().is_touch() {
                        12.5
                    } else {
                        TEXT_XS
                    })
                })
                .text_overflow(EllipsizeMode::Tail)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent_blue_text()),
        )
}

/// Renders clickable per-rule hit badges (plus optional GraphQL op badge).
pub fn rule_badges_strip(
    rule_hits: Signal<Vec<session::RuleHit>>,
    rules_summary: Signal<String>,
    gql_badge: Signal<String>,
    on_focus_hit: impl Fn(session::RuleHit) + Clone + 'static,
) -> impl IntoElement {
    ui_row()
        .flex_wrap()
        .gap_1()
        .child(when(
            move || rule_hits.with(|hits| !hits.is_empty()),
            move || {
                let focus_cb = on_focus_hit.clone();
                each(
                    move || rule_hits.get().into_iter().enumerate().collect::<Vec<_>>(),
                    |(idx, hit)| {
                        format!(
                            "{idx}:{}:{}:{}",
                            hit.group_name.as_deref().unwrap_or(""),
                            hit.line_no,
                            hit.verb
                        )
                    },
                    move |entry, _| {
                        let (_, hit) = entry.get_untracked();
                        rule_badge_chip(hit, focus_cb.clone())
                    },
                )
            },
        ))
        .child(when(
            move || {
                rule_hits.with(Vec::is_empty)
                    && !rules_summary.get().is_empty()
                    && rules_summary.get() != gql_badge.get()
            },
            move || {
                detail_text_badge(move || {
                    let all = rules_summary.get();
                    let gql = gql_badge.get();
                    if gql.is_empty() {
                        all
                    } else {
                        all.split_whitespace()
                            .filter(|tok| *tok != gql)
                            .collect::<Vec<_>>()
                            .join(" ")
                    }
                })
            },
        ))
        .child(when(
            move || !gql_badge.get().is_empty(),
            move || detail_text_badge(move || gql_badge.get()),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_markers_and_badges_format_correctly() {
        assert_eq!(rule_marker_for_flow(&[], ""), "");
        assert_eq!(rule_marker_for_flow(&[], "replace header"), "✎");
        assert_eq!(rule_marker_for_flow(&[], "map-local delay"), "↪⏱");

        let hits = vec![
            session::RuleHit {
                group_name: None,
                line_no: 3,
                verb: "replace".into(),
            },
            session::RuleHit {
                group_name: Some("qa".into()),
                line_no: 2,
                verb: "break".into(),
            },
            session::RuleHit {
                group_name: None,
                line_no: 5,
                verb: "delay".into(),
            },
        ];
        assert_eq!(rule_marker_for_flow(&hits, ""), "⏸✎⏱");
        assert_eq!(
            rule_marker_glyphs("⏸⛔↪✎⏱"),
            vec![
                Glyph::RuleBreak,
                Glyph::RuleBlock,
                Glyph::RuleMap,
                Glyph::RuleRewrite,
                Glyph::RuleTiming,
            ]
        );
        assert_eq!(
            rule_marker_glyphs("✎⏱"),
            vec![Glyph::RuleRewrite, Glyph::RuleTiming]
        );
        assert_eq!(rule_glyph_for_verb("break"), Glyph::RuleBreak);
        assert_eq!(rule_glyph_for_verb("block"), Glyph::RuleBlock);
        assert_eq!(rule_glyph_for_verb("map-local"), Glyph::RuleMap);
        assert_eq!(rule_glyph_for_verb("delay"), Glyph::RuleTiming);
        assert_eq!(rule_glyph_for_verb("replace"), Glyph::RuleRewrite);
        assert_eq!(crate::icon::glyph_strip_width(0, 12.0, 3.5), 0.0);
        assert_eq!(crate::icon::glyph_strip_width(1, 12.0, 3.5), 12.0);
        assert_eq!(crate::icon::glyph_strip_width(2, 12.0, 3.5), 27.5);
        assert_eq!(crate::icon::glyph_strip_width(3, 12.0, 3.5), 43.0);
        assert_eq!(
            rule_hover_summary(&hits, ""),
            "replace #3, [qa] break #2, delay #5"
        );
        assert_eq!(hits[0].format_badge(), "replace #3");
        assert_eq!(hits[1].format_badge(), "[qa] break #2");
        assert_eq!(
            session::RuleHit {
                group_name: None,
                line_no: 0,
                verb: "client-cert".into(),
            }
            .format_badge(),
            "client-cert"
        );
    }
}
