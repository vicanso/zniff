#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::rule_badges::{
    rule_badge_colors, rule_glyph_for_verb, rule_hover_summary, rule_marker_for_flow,
    rule_marker_glyphs,
};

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

/// Renders clickable per-rule hit badges (plus optional GraphQL op badge) in the detail summary.
pub(crate) fn detail_rule_badges(
    shown: Shown,
    profiles: ProfileSignals,
    controls: Arc<Controls>,
) -> impl IntoElement {
    zniff_ui::rule_badges::rule_badges_strip(
        shown.rule_hits,
        shown.rules,
        shown.gql_badge,
        move |hit| focus_rule_hit(profiles, &controls, &hit),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
