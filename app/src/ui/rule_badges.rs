#[allow(unused_imports)]
use super::*;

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
        "map-local" | "map-remote" | "resolve" => Some(2),
        "delay" | "throttle" => Some(4),
        _ => Some(3),
    }
}

/// Maps a rule verb to a compact vector icon for the traffic list and detail badges.
pub(crate) fn rule_glyph_for_verb(verb: &str) -> Glyph {
    rule_verb_slot(verb).map_or(Glyph::RuleRewrite, |slot| RULE_MARKERS[slot].1)
}

/// Converts a compact flow rule marker string (e.g. `"✎⏱"`) into ordered vector glyphs.
pub(crate) fn rule_marker_glyphs(marker: &str) -> Vec<Glyph> {
    marker
        .chars()
        .filter_map(|ch| RULE_MARKERS.iter().find(|(m, _)| *m == ch).map(|(_, g)| *g))
        .collect()
}

/// Builds a compact, deduplicated icon string (e.g. `✎`, `↪⏱`, `⏸`) for a flow row.
/// Returns an empty string when no rules matched.
pub(crate) fn rule_marker_for_flow(hits: &[session::RuleHit], fallback_summary: &str) -> String {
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
pub(crate) fn rule_hover_summary(hits: &[session::RuleHit], fallback_summary: &str) -> String {
    if !hits.is_empty() {
        hits.iter()
            .map(session::RuleHit::format_badge)
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        fallback_summary.to_string()
    }
}

/// Opens the rules panel switched to `hit`'s source group (or workspace) and highlights its line.
pub(crate) fn focus_rule_hit(
    profiles: ProfileSignals,
    controls: &Controls,
    hit: &session::RuleHit,
) {
    if let Some(group) = hit.group_name.as_deref()
        && !profiles
            .rule_groups
            .with_untracked(|groups| rule_group_exists(groups, Some(group)))
    {
        set_status(controls, StatusMsg::RuleGroupMissing(group.to_string()));
        return;
    }
    profiles.filter_panel_open.set(false);
    profiles.preset_panel_open.set(false);
    profiles.editing_group.set(hit.group_name.clone());
    profiles.focused_rule_line.set(if hit.line_no > 0 {
        Some((hit.group_name.clone(), hit.line_no))
    } else {
        None
    });
    profiles.rules_panel_tab.set(0);
    profiles.panel_open.set(true);
}

fn rule_badge_colors(verb: &str) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match verb {
        "block" => (status_err_bg(), status_err_fg(), status_err_fg()),
        "break" | "break-res" | "delay" | "throttle" => {
            (status_warn_bg(), status_warn_fg(), status_warn_fg())
        }
        _ => (accent_blue_soft(), accent_blue_border(), accent_blue_text()),
    }
}

fn detail_rule_hit_badge(
    hit: session::RuleHit,
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let (bg_col, border_col, fg_col) = rule_badge_colors(&hit.verb);
    let glyph = rule_glyph_for_verb(&hit.verb);
    let label = hit.format_badge();
    view()
        .max_w(px(220.0))
        .overflow_hidden()
        .tooltip(label_tip(
            "点击在规则编辑器中定位此规则",
            "Click to jump to this rule in editor",
        ))
        .child(
            button()
                .max_w(px(220.0))
                .overflow_hidden()
                .px_2()
                .py_0p5()
                .rounded(px(RADIUS_SM))
                .border_1()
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
                .on_press(move |_: &()| focus_rule_hit(profiles, &controls, &hit))
                .child(glyph_px(11.0, move || glyph, move || color(fg_col)))
                .child(
                    ui_mono_xs(label)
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
        .bg(accent_blue_soft())
        .child(
            ui_mono_xs(label)
                .text_overflow(EllipsizeMode::Tail)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent_blue_text()),
        )
}

/// Renders clickable per-rule hit badges (plus optional GraphQL op badge) in the detail summary.
pub(crate) fn detail_rule_badges(
    shown: Shown,
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    ui_row()
        .flex_wrap()
        .gap_1()
        .child(when(
            move || shown.rule_hits.with(|hits| !hits.is_empty()),
            move || {
                let badge_controls = controls.clone();
                each(
                    move || {
                        shown
                            .rule_hits
                            .get()
                            .into_iter()
                            .enumerate()
                            .collect::<Vec<_>>()
                    },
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
                        detail_rule_hit_badge(hit, profiles, badge_controls.clone())
                    },
                )
            },
        ))
        .child(when(
            move || {
                shown.rule_hits.with(Vec::is_empty)
                    && !shown.rules.get().is_empty()
                    && shown.rules.get() != shown.gql_badge.get()
            },
            move || {
                detail_text_badge(move || {
                    let all = shown.rules.get();
                    let gql = shown.gql_badge.get();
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
            move || !shown.gql_badge.get().is_empty(),
            move || detail_text_badge(move || shown.gql_badge.get()),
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
        assert_eq!(icon::glyph_strip_width(0, 12.0, 3.5), 0.0);
        assert_eq!(icon::glyph_strip_width(1, 12.0, 3.5), 12.0);
        assert_eq!(icon::glyph_strip_width(2, 12.0, 3.5), 27.5);
        assert_eq!(icon::glyph_strip_width(3, 12.0, 3.5), 43.0);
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

    #[test]
    fn rule_line_hit_counts_and_filter_autocomplete_work() {
        let mut s = session::Session::default();
        let f1 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: "/a".into(),
            url: "https://api.test/a".into(),
            request_headers: vec![],
        });
        let f2 = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".into(),
            host: "api.test".into(),
            path: "/b".into(),
            url: "https://api.test/b".into(),
            request_headers: vec![],
        });
        s.set_rule_hit_details(
            f1,
            "replace",
            vec![session::RuleHit {
                group_name: None,
                line_no: 2,
                verb: "replace".into(),
            }],
        );
        s.set_rule_hit_details(
            f2,
            "replace map-local",
            vec![
                session::RuleHit {
                    group_name: None,
                    line_no: 2,
                    verb: "replace".into(),
                },
                session::RuleHit {
                    group_name: Some("Mock".into()),
                    line_no: 4,
                    verb: "map-local".into(),
                },
            ],
        );

        let facets = s.facets();
        let cat = FilterSuggestionsCatalog::from_flows(s.iter(), &facets);
        assert_eq!(cat.hits_for_rule_line(None, 2), 2);
        assert_eq!(cat.hits_for_rule_line(None, 1), 0);
        assert_eq!(cat.hits_for_rule_line(Some("mock"), 4), 1);
        assert_eq!(cat.hits_for_rule_line(Some("MOCK"), 4), 1);
        assert_eq!(cat.hits_for_rule_line(Some("mock"), 9), 0);

        // Filter syntax validation accepts `rule:`, `rule:2`, `rule:replace`, `-rule:4`
        assert!(validate_filter_syntax("rule: ").is_empty());
        assert!(validate_filter_syntax("rule:2 ").is_empty());
        assert!(validate_filter_syntax("rule:replace ").is_empty());
        assert!(validate_filter_syntax("-rule:mock:4 ").is_empty());

        // Autocomplete suggests `rule:` prefix and session-derived rule tokens
        let prefix_sugs = suggest_filter_completions("ru", &cat, Lang::En);
        assert!(prefix_sugs.iter().any(|item| item.insert_token == "rule:"));
        let val_sugs = suggest_filter_completions("rule:", &cat, Lang::En);
        assert!(val_sugs.iter().any(|item| item.label == "replace"));
        assert!(val_sugs.iter().any(|item| item.label == "2"));

        assert_eq!(rule_filter_token_for_line(None, 3), "rule:3");
        assert_eq!(rule_filter_token_for_line(Some("mock"), 2), "rule:mock:2");
    }
}
