use super::*;

#[test]
fn filter_chips_toggle_a_whole_token() {
    assert_eq!(
        super::toggle_filter_chip("", "type:json", super::JSON_ALIASES),
        "type:json"
    );
    assert_eq!(
        super::toggle_filter_chip("api.test type:json", "type:json", super::JSON_ALIASES),
        "api.test"
    );
    assert_eq!(
        super::toggle_filter_chip("CT:JSON pin:", "type:json", super::JSON_ALIASES),
        "pin:"
    );
    assert_eq!(
        super::toggle_filter_chip("fail example", "失败", super::FAIL_ALIASES),
        "example"
    );
    assert_eq!(
        super::toggle_filter_chip("example", "失败", super::FAIL_ALIASES),
        "example 失败"
    );
    assert_eq!(
        super::toggle_filter_chip("pin: slow:", "slow:", super::SLOW_ALIASES),
        "pin:"
    );
    assert_eq!(
        super::toggle_filter_chip("", "status:4xx|5xx|err", super::ERR_ALIASES),
        "status:4xx|5xx|err"
    );
    assert_eq!(
        super::toggle_filter_chip(
            "slow: 4xx|5xx|err",
            "status:4xx|5xx|err",
            super::ERR_ALIASES
        ),
        "slow:"
    );
    assert!(!super::filter_has_token("type:jsonl", super::JSON_ALIASES));
    assert!(super::filter_has_token("pin:", super::PIN_ALIASES));
    assert!(super::filter_has_token(
        "status:4xx|5xx|err",
        super::ERR_ALIASES
    ));
}

#[test]
fn saved_filters_keep_the_newest_sixteen_without_duplicates() {
    let saved: Vec<String> = (0..16).map(|n| format!("f{n}")).collect();
    let next = super::push_saved_filter(&saved, "fresh");
    assert_eq!(next.len(), 16);
    assert_eq!(next[0], "fresh");
    assert!(!next.iter().any(|item| item == "f15"));
    assert_eq!(
        super::push_saved_filter(&["a".into()], "  "),
        vec!["a".to_string()]
    );
    assert_eq!(
        super::push_saved_filter(&["a".into(), "b".into()], "b"),
        vec!["b".to_string(), "a".to_string()]
    );
}

#[test]
fn structured_filter_fields_sync_host_path_and_exclude_or() {
    let f = super::set_host_or("GET", "api.example.com | *.cdn.com, sub.test");
    assert_eq!(f, "host:api.example.com|*.cdn.com|sub.test GET");
    assert_eq!(
        super::extract_host_or(&f),
        "api.example.com | *.cdn.com | sub.test"
    );
    let f = super::set_path_or(&f, "/v1 | /auth");
    assert_eq!(
        f,
        "host:api.example.com|*.cdn.com|sub.test GET path:/v1|/auth"
    );
    assert_eq!(super::extract_path_or(&f), "/v1 | /auth");
    let f = super::set_exclude_or(&f, "ads.test | /health");
    assert_eq!(super::extract_exclude_or(&f), "ads.test | /health");
}

#[test]
fn facet_toggles_host_app_and_mute_tokens_cleanly() {
    let f0 = "type:json";
    let f1 = super::toggle_host_facet(f0, "api.example.com");
    assert_eq!(f1, "host:api.example.com type:json");
    assert!(super::host_facet_active(&f1, "api.example.com"));
    let f2 = super::toggle_host_facet(&f1, "cdn.example.com");
    assert_eq!(f2, "host:api.example.com|cdn.example.com type:json");
    let f3 = super::toggle_host_facet(&f2, "api.example.com");
    assert_eq!(f3, "host:cdn.example.com type:json");
    let f4 = super::toggle_host_facet(&f3, "cdn.example.com");
    assert_eq!(f4, "type:json");

    let a1 = super::toggle_app_facet("type:json", "Google_Chrome");
    assert_eq!(a1, "type:json app:Google_Chrome");
    assert!(super::app_facet_active(&a1, "google_chrome"));
    let a2 = super::toggle_app_facet(&a1, "curl");
    assert_eq!(a2, "type:json app:Google_Chrome|curl");
    let a3 = super::toggle_app_facet(&a2, "Google_Chrome");
    assert_eq!(a3, "type:json app:curl");

    let m1 = super::toggle_mute_facet("type:json", "ads.example.com");
    assert_eq!(m1, "type:json mute:ads.example.com");
    assert!(super::mute_facet_active(&m1, "ads.example.com"));
    let m2 = super::toggle_mute_facet(&m1, "ads.example.com");
    assert_eq!(m2, "type:json");
}

#[test]
fn merge_secondary_filter_deduplicates_tokens_and_normalizes_pipes() {
    assert_eq!(
        super::merge_secondary_filter("host:a.test type:json", "type:JSON path:/v1 | /v2"),
        "host:a.test type:json path:/v1|/v2"
    );
    assert_eq!(
        super::merge_secondary_filter("", "  slow:   pin: "),
        "slow: pin:"
    );
    assert_eq!(super::merge_secondary_filter("GET", "   "), "GET");
}

#[test]
fn unified_error_filter_matches_4xx_5xx_and_transport_err_while_fail_stays_transport_only() {
    use crate::session::{FlowDraft, Protocol, Session};

    let mut session = Session::default();
    let ok_id = session.open(FlowDraft {
        method: "GET".into(),
        url: "http://example.com/ok".into(),
        host: "example.com".into(),
        path: "/ok".into(),
        protocol: Protocol::Http11,
        request_headers: Vec::new(),
    });
    session.set_response(ok_id, 200, Vec::new(), None);
    let client_err_id = session.open(FlowDraft {
        method: "GET".into(),
        url: "http://example.com/missing".into(),
        host: "example.com".into(),
        path: "/missing".into(),
        protocol: Protocol::Http11,
        request_headers: Vec::new(),
    });
    session.set_response(client_err_id, 404, Vec::new(), None);
    let server_err_id = session.open(FlowDraft {
        method: "GET".into(),
        url: "http://example.com/gw".into(),
        host: "example.com".into(),
        path: "/gw".into(),
        protocol: Protocol::Http11,
        request_headers: Vec::new(),
    });
    session.set_response(server_err_id, 502, Vec::new(), None);
    let transport_err_id = session.open(FlowDraft {
        method: "GET".into(),
        url: "http://example.com/down".into(),
        host: "example.com".into(),
        path: "/down".into(),
        protocol: Protocol::Http11,
        request_headers: Vec::new(),
    });
    session.set_error(transport_err_id, "connection refused");

    assert_eq!(
        session.ids_matching("status:4xx|5xx|err"),
        vec![client_err_id, server_err_id, transport_err_id]
    );
    assert_eq!(session.ids_matching("失败"), vec![transport_err_id]);
    assert_eq!(session.ids_matching("err"), vec![transport_err_id]);
}

#[test]
fn root_domain_and_grouping_collapse_subdomains_cleanly() {
    assert_eq!(super::root_domain("mbd.baidu.com"), "baidu.com");
    assert_eq!(super::root_domain("assets.msn.cn"), "msn.cn");
    assert_eq!(super::root_domain("api.example.com.cn"), "example.com.cn");
    assert_eq!(super::root_domain("127.0.0.1:8877"), "127.0.0.1");

    let entries = vec![
        crate::session::FacetEntry {
            label: "mbd.baidu.com".into(),
            token: "mbd.baidu.com".into(),
            kind: crate::session::FacetKind::Domain,
            count: 5,
            error_count: 0,
        },
        crate::session::FacetEntry {
            label: "sp1.baidu.com".into(),
            token: "sp1.baidu.com".into(),
            kind: crate::session::FacetKind::Domain,
            count: 4,
            error_count: 0,
        },
        crate::session::FacetEntry {
            label: "assets.msn.cn".into(),
            token: "assets.msn.cn".into(),
            kind: crate::session::FacetKind::Domain,
            count: 22,
            error_count: 0,
        },
    ];
    let groups = super::group_domains_by_root(&entries, "");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].root, "msn.cn");
    assert_eq!(groups[0].total_count, 22);
    assert_eq!(groups[1].root, "baidu.com");
    assert_eq!(groups[1].total_count, 9);
    assert_eq!(groups[1].entries.len(), 2);

    let filtered = super::group_domains_by_root(&entries, "sp1");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].entries[0].token, "sp1.baidu.com");
}

#[test]
fn toggle_root_domain_facet_switches_wildcard_and_root_tokens() {
    let next = super::toggle_root_domain_facet("", "shop.io");
    assert!(super::root_domain_facet_active(&next, "shop.io"));
    assert_eq!(next, "host:*.shop.io|shop.io");
    let cleared = super::toggle_root_domain_facet(&next, "shop.io");
    assert!(!super::root_domain_facet_active(&cleared, "shop.io"));
    assert!(cleared.is_empty());
}

#[tokio::test]
async fn sidebar_quick_filter_chips_fit_on_single_row_zh_en() {
    use crate::session::SessionFacets;
    use std::cell::Cell;

    thread_local! {
        static CHIP_SIDEBAR_W: Cell<f32> = const { Cell::new(240.0) };
        static CHIP_SIDEBAR_LANG: Cell<crate::i18n::Lang> = const { Cell::new(crate::i18n::Lang::Zh) };
    }

    #[component]
    fn QuickChipSidebarHarness() -> impl IntoElement {
        provide_context(signal(Some(CHIP_SIDEBAR_LANG.with(Cell::get))));
        super::provide_mono_font(false);
        let facets = signal(SessionFacets::default());
        let filter = signal(String::new());
        let width = signal(CHIP_SIDEBAR_W.with(Cell::get));
        let collapsed = signal(false);
        view()
            .w(px(300.0))
            .h(px(400.0))
            .child(super::facet_sidebar(facets, filter, width, collapsed))
    }

    for (lang, labels) in [
        (crate::i18n::Lang::Zh, ["慢请求", "出错", "JSON", "星标"]),
        (crate::i18n::Lang::En, ["Slow", "Error", "JSON", "Star"]),
    ] {
        let sidebar_w = super::SIDEBAR_WIDTH_DEFAULT;
        CHIP_SIDEBAR_LANG.with(|c| c.set(lang));
        CHIP_SIDEBAR_W.with(|c| c.set(sidebar_w));
        let (_core, tree) =
            mount_headless_component::<QuickChipSidebarHarness>(Size::new(px(300.0), px(400.0)));
        let chip_frames: Vec<_> = labels
            .iter()
            .map(|label| {
                let text_id = tree
                    .texts
                    .iter()
                    .find_map(|(id, t)| (t == label).then_some(*id))
                    .unwrap_or_else(|| panic!("missing chip {label:?} at width={sidebar_w}"));
                let chip_id = tree.parent[&text_id];
                (*label, tree.abs_frame(chip_id))
            })
            .collect();
        let y0 = chip_frames[0].1.origin.y.0;
        let content_right = sidebar_w - 5.0 - 8.0;
        for (label, frame) in &chip_frames {
            assert!(
                (frame.origin.y.0 - y0).abs() < 4.0,
                "{lang:?} width={sidebar_w}: chip {label:?} wrapped to second row: {chip_frames:?}"
            );
            assert!(
                frame.origin.x.0 + frame.size.width.0 <= content_right,
                "{lang:?} width={sidebar_w}: chip {label:?} overflowed sidebar: {frame:?}"
            );
        }
    }
}

#[test]
fn list_empty_subtitle_reflects_running_and_filter_state() {
    use crate::i18n::Lang;

    assert_eq!(
        super::list_empty_subtitle(Lang::En, false, false),
        "Press Start to capture HTTP(S)"
    );
    assert_eq!(
        super::list_empty_subtitle(Lang::En, false, true),
        "Listening, waiting for HTTP(S) traffic"
    );
    assert_eq!(
        super::list_empty_subtitle(Lang::En, true, true),
        "Try a different filter"
    );
    assert_eq!(
        super::list_empty_subtitle(Lang::Zh, false, false),
        "点击右上角「开始」捕获 HTTP(S) 请求"
    );
    assert_eq!(
        super::list_empty_subtitle(Lang::Zh, false, true),
        "正在监听，等待 HTTP(S) 请求"
    );
    assert_eq!(
        super::list_empty_subtitle(Lang::Zh, true, false),
        "试试调整上方的过滤关键词"
    );

    #[component]
    fn ListEmptyHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        let step = signal(0_u8);
        let filter = signal(String::new());
        let main_filter = signal(String::new());
        let filter_enabled = signal(true);
        let list_filter = signal(String::new());
        let diagnosis = signal(super::EmptyFilterDiagnosis::default());
        let running = signal(false);
        view()
            .w(px(500.0))
            .h(px(300.0))
            .on_press(move || {
                let next = step.get() + 1;
                step.set(next);
                match next {
                    1 => running.set(true),
                    _ => filter.set("host:example.com".into()),
                }
            })
            .child(super::list_empty(
                super::tests_v05::make_empty_filter_state(
                    filter,
                    main_filter,
                    filter_enabled,
                    list_filter,
                    diagnosis,
                    running,
                ),
            ))
    }

    let (mut core, mut tree) =
        mount_headless_component::<ListEmptyHarness>(Size::new(px(500.0), px(300.0)));
    assert_eq!(
        tree.collect_live_texts(2),
        vec!["No traffic yet", "Press Start to capture HTTP(S)"]
    );

    tree.press_node(&mut core, 2);
    assert_eq!(
        tree.collect_live_texts(2),
        vec!["No traffic yet", "Listening, waiting for HTTP(S) traffic"]
    );

    tree.press_node(&mut core, 2);
    assert_eq!(
        tree.collect_live_texts(2),
        vec![
            "No matching traffic",
            "Try a different filter",
            "Clear filter"
        ]
    );
}

#[test]
fn empty_filter_diagnosis_identifies_blocking_tokens_and_combinations() {
    use crate::i18n::Lang;
    use crate::session::{FlowDraft, Protocol, Session};

    let mut session = Session::default();
    // Empty session returns default diagnosis and no formatted text.
    let empty_diag = super::diagnose_empty_filter(&session, "host:missing.local", true, "");
    assert_eq!(empty_diag.total_flows, 0);
    assert!(super::format_empty_filter_diagnosis(Lang::En, &empty_diag).is_none());

    let id1 = session.open(FlowDraft {
        method: "GET".into(),
        url: "https://api.local/v1/users".into(),
        host: "api.local".into(),
        path: "/v1/users".into(),
        protocol: Protocol::Http2,
        request_headers: vec![("accept".into(), "application/json".into())],
    });
    session.set_response(id1, 200, vec![], None);

    let id2 = session.open(FlowDraft {
        method: "POST".into(),
        url: "https://auth.local/login".into(),
        host: "auth.local".into(),
        path: "/login".into(),
        protocol: Protocol::Http2,
        request_headers: vec![],
    });
    session.set_response(id2, 500, vec![], None);

    // Single blocking token
    let d1 = super::diagnose_empty_filter(&session, "host:api.local status:404", true, "");
    assert_eq!(d1.total_flows, 2);
    assert_eq!(d1.blocking_tokens, vec!["status:404"]);
    assert!(!d1.combined_mismatch);
    assert_eq!(
        super::format_empty_filter_diagnosis(Lang::En, &d1).as_deref(),
        Some("2 flows in session, but \"status:404\" matched 0")
    );
    assert_eq!(
        super::format_empty_filter_diagnosis(Lang::Zh, &d1).as_deref(),
        Some("共 2 条流量，过滤词「status:404」未匹配到任何记录")
    );

    // Multiple blocking tokens + pipe OR preserved as one token
    let d2 = super::diagnose_empty_filter(
        &session,
        "host:nope.local | ghost.local status:404 method:DELETE path:/missing",
        true,
        "",
    );
    assert_eq!(
        d2.blocking_tokens,
        vec![
            "host:nope.local|ghost.local",
            "status:404",
            "method:DELETE",
            "path:/missing",
        ]
    );
    let en_multi = super::format_empty_filter_diagnosis(Lang::En, &d2).unwrap();
    assert!(en_multi.contains("host:nope.local|ghost.local"));
    assert!(en_multi.contains("(+1 more)"));
    let zh_multi = super::format_empty_filter_diagnosis(Lang::Zh, &d2).unwrap();
    assert!(zh_multi.contains("等 1 项"));

    // Combined mismatch within a single filter (each token matches 1 flow, together 0)
    let d3 = super::diagnose_empty_filter(&session, "host:api.local status:500", true, "");
    assert!(d3.blocking_tokens.is_empty());
    assert!(d3.combined_mismatch);
    assert!(!d3.both_filters_active);
    assert!(
        super::format_empty_filter_diagnosis(Lang::En, &d3)
            .unwrap()
            .contains("combination matches 0")
    );
    assert!(
        super::format_empty_filter_diagnosis(Lang::Zh, &d3)
            .unwrap()
            .contains("组合条件无交集")
    );

    // Combined mismatch across primary and secondary filters
    let d4 = super::diagnose_empty_filter(&session, "host:api.local", true, "status:500");
    assert!(d4.blocking_tokens.is_empty());
    assert!(d4.combined_mismatch);
    assert!(d4.both_filters_active);
    assert!(!d4.primary_empty);
    assert!(!d4.secondary_empty);
    assert!(
        super::format_empty_filter_diagnosis(Lang::En, &d4)
            .unwrap()
            .contains("primary and secondary filters do not overlap")
    );
    assert!(
        super::format_empty_filter_diagnosis(Lang::Zh, &d4)
            .unwrap()
            .contains("主过滤与二次过滤叠加后无交集")
    );

    // Paused primary filter is ignored when diagnosing secondary filter
    let d5 = super::diagnose_empty_filter(&session, "host:missing.local", false, "status:404");
    assert_eq!(d5.blocking_tokens, vec!["status:404"]);
    assert!(!d5.both_filters_active);
}

#[test]
fn list_empty_action_buttons_pause_and_clear_filters() {
    use crate::i18n::Lang;

    #[component]
    fn ActionableEmptyHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        let main_filter = signal(String::from("host:api.local"));
        let filter_enabled = signal(true);
        let list_filter = signal(String::from("status:404"));
        let effective_filter = signal(String::from("host:api.local\nstatus:404"));
        effect(move || {
            let primary = if filter_enabled.get() {
                main_filter.get()
            } else {
                String::new()
            };
            effective_filter.set(crate::session::combine_filters(
                &primary,
                &list_filter.get(),
            ));
        });
        let diagnosis = signal(super::EmptyFilterDiagnosis {
            total_flows: 5,
            blocking_tokens: vec!["status:404".into()],
            ..super::EmptyFilterDiagnosis::default()
        });
        let running = signal(true);
        view().w(px(500.0)).h(px(300.0)).child(super::list_empty(
            super::tests_v05::make_empty_filter_state(
                effective_filter,
                main_filter,
                filter_enabled,
                list_filter,
                diagnosis,
                running,
            ),
        ))
    }

    let find_button = |tree: &HeadlessMountTree, label: &str| -> Option<u32> {
        let text_id = tree.texts.iter().find_map(|(id, text)| {
            (text == label && tree.parent.contains_key(id)).then_some(*id)
        })?;
        tree.parent.get(&text_id).copied()
    };

    let (mut core, mut tree) =
        mount_headless_component::<ActionableEmptyHarness>(Size::new(px(500.0), px(300.0)));
    let texts = tree.collect_live_texts(2);
    assert!(texts.iter().any(|t| t.contains("\"status:404\" matched 0")));
    assert!(texts.iter().any(|t| t == "Clear filter"));
    assert!(texts.iter().any(|t| t == "Pause primary filter"));

    // Press "Pause primary filter" -> pause button disappears, secondary filter still active.
    let pause_id = find_button(&tree, "Pause primary filter").expect("pause button");
    tree.press_node(&mut core, pause_id);
    assert!(find_button(&tree, "Pause primary filter").is_none());
    assert!(find_button(&tree, "Clear filter").is_some());

    // Press "Clear filter" -> clears remaining secondary filter, returns to unfiltered empty state.
    let clear_id = find_button(&tree, "Clear filter").expect("clear button");
    tree.press_node(&mut core, clear_id);
    let texts_after = tree.collect_live_texts(2);
    assert_eq!(
        texts_after,
        vec!["No traffic yet", "Listening, waiting for HTTP(S) traffic"]
    );
}

#[test]
fn filter_syntax_validation_flags_errors_and_allows_in_progress_prefix() {
    use crate::i18n::Lang;

    // Valid expressions produce zero errors.
    assert!(super::validate_filter_syntax("").is_empty());
    assert!(
        super::validate_filter_syntax("host:api.local status:2xx|500 -method:OPTIONS pin: slow:")
            .is_empty()
    );
    assert!(
        super::validate_filter_syntax("https://api.local/v1 example.com:8080 localhost:3000")
            .is_empty()
    );
    // Trailing in-progress `host:` does not flash a false red error.
    assert!(super::validate_filter_syntax("host:").is_empty());
    assert!(super::validate_filter_syntax("status:200|").is_empty());

    // Unknown prefix
    let errs = super::validate_filter_syntax("staus:500");
    assert_eq!(errs.len(), 1);
    assert!(matches!(
        errs[0].kind,
        super::FilterSyntaxErrorKind::UnknownPrefix(ref p) if p == "staus:"
    ));
    assert!(super::format_filter_syntax_error(Lang::En, &errs[0]).contains("staus:"));
    assert!(super::format_filter_syntax_error(Lang::Zh, &errs[0]).contains("staus:"));

    // Invalid status value
    let errs = super::validate_filter_syntax("status:200|bogus");
    assert_eq!(errs.len(), 1);
    assert!(matches!(
        errs[0].kind,
        super::FilterSyntaxErrorKind::InvalidStatus(ref v) if v == "bogus"
    ));

    // Missing value when followed by whitespace
    let errs = super::validate_filter_syntax("host: api.local");
    assert_eq!(errs.len(), 1);
    assert!(matches!(
        errs[0].kind,
        super::FilterSyntaxErrorKind::MissingValue(ref p) if p == "host:"
    ));

    // Unexpected value on flag-only prefix
    let errs = super::validate_filter_syntax("pin:yes");
    assert_eq!(errs.len(), 1);
    assert!(matches!(
        errs[0].kind,
        super::FilterSyntaxErrorKind::UnexpectedValue(ref p) if p == "pin:"
    ));

    // Empty OR segment
    let errs = super::validate_filter_syntax("host:a.local||b.local");
    assert_eq!(errs.len(), 1);
    assert!(matches!(
        errs[0].kind,
        super::FilterSyntaxErrorKind::EmptyOrSegment(_)
    ));
}

#[test]
fn filter_autocomplete_suggests_prefixes_and_session_values_with_or_support() {
    use crate::i18n::Lang;

    let catalog = super::FilterSuggestionsCatalog {
        hosts: vec![
            "api.local".into(),
            "auth.local".into(),
            "cdn.example.com".into(),
        ],
        statuses: vec!["502".into(), "200".into(), "err".into()],
        apps: vec!["curl".into(), "Chrome".into()],
        graphql_ops: vec!["GetUser".into(), "UpdateCart".into()],
        methods: vec!["POST".into(), "GET".into()],
        ..Default::default()
    };

    // Prefix completion (including negated prefix)
    let pref = super::suggest_filter_completions("-ho", &catalog, Lang::En);
    assert_eq!(pref[0].insert_token, "-host:");
    assert!(!pref[0].append_space);
    assert_eq!(super::apply_filter_suggestion("-ho", &pref[0]), "-host:");

    // Host value completion from session catalog (prefix matches first, then substring)
    let hosts = super::suggest_filter_completions("host:a", &catalog, Lang::En);
    let labels: Vec<&str> = hosts.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, vec!["api.local", "auth.local", "cdn.example.com"]);
    assert_eq!(
        super::apply_filter_suggestion("host:a", &hosts[0]),
        "host:api.local "
    );

    // OR-chain value completion excludes already-used host (`api.local`)
    let or_hosts = super::suggest_filter_completions("host:api.local|a", &catalog, Lang::En);
    assert!(!or_hosts.iter().any(|s| s.label == "api.local"));
    assert_eq!(or_hosts[0].insert_token, "host:api.local|auth.local");

    // Status, app, and GraphQL op completion from session catalog
    let statuses = super::suggest_filter_completions("status:5", &catalog, Lang::En);
    assert_eq!(statuses[0].label, "502");
    let apps = super::suggest_filter_completions("app:cu", &catalog, Lang::En);
    assert_eq!(apps[0].insert_token, "app:curl");
    let ops = super::suggest_filter_completions("op:get", &catalog, Lang::En);
    assert_eq!(ops[0].insert_token, "op:GetUser");
}

#[test]
fn filter_assist_input_shows_inline_error_and_applies_autocomplete_click() {
    use crate::i18n::Lang;
    use nsh_core::{EventKind, EventPayload, PressEvent};

    #[component]
    fn FilterAssistHarness() -> impl IntoElement {
        provide_context(signal(Some(Lang::En)));
        provide_context(signal(super::FilterSuggestionsCatalog {
            hosts: vec!["api.local".into(), "auth.local".into()],
            ..super::FilterSuggestionsCatalog::default()
        }));
        let value = signal(String::new());
        let focus = element_ref();
        view()
            .w(px(420.0))
            .h(px(260.0))
            .flex_col()
            .child(super::filter_assist_input(
                value, "Filter", 30.0, 10.0, focus,
            ))
            .child(super::filter_syntax_error_strip(value))
            .child(
                view()
                    .label("set-bad")
                    .on_press(move || value.set("staus:500".into())),
            )
    }

    let (mut core, mut tree) =
        mount_headless_component::<FilterAssistHarness>(Size::new(px(420.0), px(260.0)));

    // Find the Input node and fire ChangeText("host:ap") to trigger autocomplete popup.
    let input_id = tree
        .kinds
        .iter()
        .find_map(|(id, kind)| (*kind == nsh_core::ViewKind::Input).then_some(*id))
        .expect("input mounted");
    core.component_event(
        input_id,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "host:ap".into(),
            count: 1,
        },
    );
    tree.pump(&mut core);
    let texts = tree.collect_live_texts(1);
    assert!(
        texts.iter().any(|t| t == "api.local"),
        "expected autocomplete popup to suggest api.local, got: {texts:?}"
    );

    // Click the suggestion row -> updates filter value.
    let label_id = tree
        .texts
        .iter()
        .find_map(|(id, text)| (text == "api.local" && tree.parent.contains_key(id)).then_some(*id))
        .expect("suggestion text");
    let row_id = tree.parent[&label_id];
    core.component_event(
        row_id,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    tree.pump(&mut core);

    // Fire an invalid syntax change -> inline error strip renders.
    core.component_event(
        input_id,
        EventKind::ChangeText,
        &EventPayload::Text {
            text: "staus:500".into(),
            count: 2,
        },
    );
    tree.pump(&mut core);
    let err_texts = tree.collect_live_texts(2);
    assert!(
        err_texts
            .iter()
            .any(|t| t.contains("Unknown filter prefix \"staus:\"")),
        "expected inline syntax error message, got: {err_texts:?}"
    );
}

#[test]
fn grpc_filter_autocomplete_catalog_and_syntax_validation() {
    use crate::i18n::Lang;

    let mut session = session::Session::default();
    let g_ok = session.open(session::FlowDraft {
        protocol: session::Protocol::Http2,
        method: "POST".into(),
        host: "grpc.vicanso.dev".into(),
        path: "/vicanso.Echo/Say".into(),
        url: "https://grpc.vicanso.dev/vicanso.Echo/Say".into(),
        request_headers: vec![("content-type".into(), "application/grpc".into())],
    });
    session.replace_response(
        g_ok,
        200,
        vec![("content-type".into(), "application/grpc".into())],
        Vec::new(),
    );
    session.set_response_trailers(g_ok, vec![("grpc-status".into(), "0".into())]);

    let g_err = session.open(session::FlowDraft {
        protocol: session::Protocol::Http2,
        method: "POST".into(),
        host: "grpc.vicanso.dev".into(),
        path: "/vicanso.Echo/Fail".into(),
        url: "https://grpc.vicanso.dev/vicanso.Echo/Fail".into(),
        request_headers: vec![("content-type".into(), "application/grpc".into())],
    });
    session.replace_response(
        g_err,
        200,
        vec![
            ("content-type".into(), "application/grpc".into()),
            ("grpc-status".into(), "14".into()),
        ],
        Vec::new(),
    );

    let flows: Vec<session::Flow> = session.iter().cloned().collect();
    let facets = session::SessionFacets::from_flows(&flows);
    let catalog = super::FilterSuggestionsCatalog::from_flows(&flows, &facets);
    assert!(catalog.grpc_statuses.contains(&"0".to_string()));
    assert!(catalog.grpc_statuses.contains(&"14".to_string()));
    assert!(catalog.grpc_statuses.contains(&"err".to_string()));

    let suggestions = super::suggest_filter_completions("grpc:", &catalog, Lang::En);
    assert!(suggestions.iter().any(|s| s.insert_token == "grpc:14"));
    assert!(suggestions.iter().any(|s| s.insert_token == "grpc:ok"));

    assert!(super::validate_filter_syntax("grpc: -grpc:0 grpc:not_found").is_empty());
    let errs = super::validate_filter_syntax("grpc:bogus");
    assert_eq!(errs.len(), 1);
    assert!(super::format_filter_syntax_error(Lang::En, &errs[0]).contains("NOT_FOUND"));
}
