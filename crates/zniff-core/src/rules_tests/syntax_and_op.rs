use super::*;

fn assert_no_cache_header_effects(rules: &[Rule]) {
    let eff = effect(rules, "example.com", "/api/items");
    assert!(eff.action.is_none());
    assert_eq!(hit_summary(rules, "example.com", "/api/items"), "no-cache");

    let mut req_headers = vec![
        (
            "If-Modified-Since".to_string(),
            "Wed, 21 Oct 2015 07:28:00 GMT".to_string(),
        ),
        ("If-None-Match".to_string(), "\"abc\"".to_string()),
        ("Cache-Control".to_string(), "max-age=3600".to_string()),
    ];
    apply_header_ops(&mut req_headers, &eff.request_headers);
    assert_eq!(
        req_headers,
        vec![
            (
                "Cache-Control".to_string(),
                "no-cache, no-store, must-revalidate".to_string()
            ),
            ("Pragma".to_string(), "no-cache".to_string()),
        ]
    );

    let mut res_headers = vec![
        ("ETag".to_string(), "\"abc\"".to_string()),
        (
            "Last-Modified".to_string(),
            "Wed, 21 Oct 2015 07:28:00 GMT".to_string(),
        ),
    ];
    apply_header_ops(&mut res_headers, &eff.response_headers);
    assert_eq!(
        res_headers,
        vec![
            (
                "Cache-Control".to_string(),
                "no-cache, no-store, must-revalidate".to_string()
            ),
            ("Pragma".to_string(), "no-cache".to_string()),
            ("Expires".to_string(), "0".to_string()),
        ]
    );
}

#[test]
fn no_cache_and_block_rules_parse_and_apply_effects() {
    let rules = parse_rules(
        "no-cache example.com/api\n\
         nocache example.com/graphql op=GetUser\n\
         block ads.example.com/track\n\
         block api.example.com/ban status=451\n\
         block bad.example.com/v1 drop\n\
         block example.com/graphql reset op=DeleteAccount\n",
    );
    assert_eq!(rules.len(), 6);
    assert_no_cache_header_effects(&rules);

    assert_eq!(
        effect(&rules, "ads.example.com", "/track/pixel").action,
        Some(Action::Block {
            drop_conn: false,
            status: 403
        })
    );
    assert_eq!(
        hit_summary(&rules, "ads.example.com", "/track/pixel"),
        "block"
    );
    assert_eq!(
        effect(&rules, "api.example.com", "/ban/check").action,
        Some(Action::Block {
            drop_conn: false,
            status: 451
        })
    );
    assert_eq!(
        effect(&rules, "bad.example.com", "/v1/ping").action,
        Some(Action::Block {
            drop_conn: true,
            status: 403
        })
    );

    let gql_get = effect_with_ops(&rules, "example.com", "/graphql", &["GetUser".to_string()]);
    assert!(gql_get.action.is_none() && !gql_get.request_headers.is_empty());
    let gql_del = effect_with_ops(
        &rules,
        "example.com",
        "/graphql",
        &["DeleteAccount".to_string()],
    );
    assert_eq!(
        gql_del.action,
        Some(Action::Block {
            drop_conn: true,
            status: 403
        })
    );

    assert_eq!(
        append_quick_rule("", QuickRule::NoCache, "example.com/api", false, "", "").unwrap(),
        "no-cache example.com/api\n"
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::NoCache,
            "example.com/graphql",
            false,
            "GetUser",
            ""
        )
        .unwrap(),
        "no-cache example.com/graphql op=GetUser\n"
    );
    assert_eq!(
        append_quick_rule("", QuickRule::Block, "ads.example.com", false, "", "").unwrap(),
        "block ads.example.com\n"
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Block,
            "ads.example.com",
            false,
            "451",
            "GetAd"
        )
        .unwrap(),
        "block ads.example.com status=451 op=GetAd\n"
    );
    assert_eq!(
        append_quick_rule("", QuickRule::Block, "ads.example.com", true, "GetAd", "").unwrap(),
        "block ads.example.com drop op=GetAd\n"
    );
}

#[test]
fn test_map_remote_path_joining_and_query_preservation() {
    // 1. Subpath and query preservation
    assert_eq!(
        map_remote_path("/v2", "/api", "/api/users?id=1"),
        "/v2/users?id=1"
    );
    // 2. Trailing slash on target
    assert_eq!(
        map_remote_path("/v2/", "/api", "/api/users?id=1"),
        "/v2/users?id=1"
    );
    // 3. Root target path
    assert_eq!(
        map_remote_path("/", "/api", "/api/users?id=1"),
        "/users?id=1"
    );
    // 4. Whole-domain map (prefix "/")
    assert_eq!(
        map_remote_path("/v2", "/", "/api/users?id=1"),
        "/v2/api/users?id=1"
    );
    // 5. Trailing slash on prefix
    assert_eq!(
        map_remote_path("/v2", "/api/", "/api/users?id=1"),
        "/v2/users?id=1"
    );
    // 6. Exact match without subpath
    assert_eq!(map_remote_path("/v2", "/api", "/api"), "/v2");
    // 7. Trailing slash on request
    assert_eq!(map_remote_path("/v2", "/api", "/api/"), "/v2/");
    // 8. Destination URL with existing query parameter
    assert_eq!(
        map_remote_path("/v2?dest=true", "/api", "/api/users?id=1"),
        "/v2/users?dest=true&id=1"
    );
    // 9. Request without query
    assert_eq!(map_remote_path("/v2", "/api", "/api/users"), "/v2/users");
}

#[test]
fn rule_path_prefix_does_not_match_across_segment_boundaries() {
    let rules = parse_rules("break example.com/api\n");
    assert_eq!(rules.len(), 1);

    // Exact and subsegment matches
    assert!(rules[0].matches("example.com", "/api"));
    assert!(rules[0].matches("example.com", "/api/"));
    assert!(rules[0].matches("example.com", "/api/users"));
    assert!(rules[0].matches("example.com", "/api/users?query=1"));

    // Boundary isolation: must NOT match across segment boundaries
    assert!(!rules[0].matches("example.com", "/apix"));
    assert!(!rules[0].matches("example.com", "/api-docs"));
    assert!(!rules[0].matches("example.com", "/api2"));
    assert!(!rules[0].matches("example.com", "/apix/users"));

    // Trailing slash in prefix definition
    let slash_rules = parse_rules("break example.com/api/\n");
    assert!(slash_rules[0].matches("example.com", "/api"));
    assert!(slash_rules[0].matches("example.com", "/api/"));
    assert!(slash_rules[0].matches("example.com", "/api/users"));
    assert!(!slash_rules[0].matches("example.com", "/apix"));
    assert!(!slash_rules[0].matches("example.com", "/api-docs"));

    // Multi-path OR prefix
    let multi_rules = parse_rules("break example.com/api|/v1\n");
    assert!(multi_rules[0].matches("example.com", "/api/users"));
    assert!(multi_rules[0].matches("example.com", "/v1/auth"));
    assert!(!multi_rules[0].matches("example.com", "/apix"));
    assert!(!multi_rules[0].matches("example.com", "/v10"));
}

#[test]
fn op_parameter_extracts_cleanly_on_json_header_and_delay_rules() {
    let rules = parse_rules(
        "json 127.0.0.1/graphql res set /data/tagged 1 op=Other\n\
         json 127.0.0.1/graphql res set /data/user {\"id\":1} op=GetUser\n\
         json 127.0.0.1/graphql res del /data/secret op=GetCart\n\
         header 127.0.0.1/graphql res set X-A b op=Foo\n\
         header 127.0.0.1/graphql res set X-Title \"hello world\" op=Foo\n\
         header 127.0.0.1/graphql req del Cookie op=NoAuth\n\
         query 127.0.0.1/graphql set token=abc op=Foo\n\
         query 127.0.0.1/graphql del secret op=Bar\n\
         replace 127.0.0.1/graphql res a -> b op=Baz\n\
         delay 127.0.0.1/graphql 500ms op=SlowQuery\n",
    );
    assert_eq!(rules.len(), 10);

    // Verify op accessor
    assert_eq!(rules[0].op(), Some("Other"));
    assert_eq!(rules[1].op(), Some("GetUser"));
    assert_eq!(rules[2].op(), Some("GetCart"));
    assert_eq!(rules[3].op(), Some("Foo"));
    assert_eq!(rules[4].op(), Some("Foo"));
    assert_eq!(rules[5].op(), Some("NoAuth"));
    assert_eq!(rules[6].op(), Some("Foo"));
    assert_eq!(rules[7].op(), Some("Bar"));
    assert_eq!(rules[8].op(), Some("Baz"));
    assert_eq!(rules[9].op(), Some("SlowQuery"));

    // Verify values were NOT polluted by op= string
    match &rules[0] {
        Rule::Json { value, .. } => assert_eq!(*value, serde_json::json!(1)),
        _ => panic!("expected Json"),
    }
    match &rules[1] {
        Rule::Json { value, .. } => assert_eq!(*value, serde_json::json!({"id": 1})),
        _ => panic!("expected Json"),
    }
    match &rules[3] {
        Rule::Header { value, .. } => assert_eq!(value, "b"),
        _ => panic!("expected Header"),
    }
    match &rules[4] {
        Rule::Header { value, .. } => assert_eq!(value, "hello world"),
        _ => panic!("expected Header"),
    }
    match &rules[6] {
        Rule::Query { name, value, .. } => {
            assert_eq!(name, "token");
            assert_eq!(value, "abc");
        }
        _ => panic!("expected Query"),
    }
    match &rules[8] {
        Rule::Replace { from, to, .. } => {
            assert_eq!(from, "a");
            assert_eq!(to, "b");
        }
        _ => panic!("expected Replace"),
    }

    // Operation-scoped matching
    let eff_other = effect_with_ops(&rules, "127.0.0.1", "/graphql", &["Other".to_string()]);
    assert_eq!(eff_other.response_json_ops.len(), 1);

    let eff_unmatched =
        effect_with_ops(&rules, "127.0.0.1", "/graphql", &["Unrelated".to_string()]);
    assert_eq!(eff_unmatched.response_json_ops.len(), 0);
    assert_eq!(eff_unmatched.response_headers.len(), 0);
    assert_eq!(eff_unmatched.delay, std::time::Duration::ZERO);

    // Invalid syntax detection: trailing op= on unsupported rules or malformed op
    assert_eq!(
        invalid_rule_lines(
            "cors example.com op=Other\n\
             header example.com res set X-A b op=\n\
             delay example.com 1s extra\n\
             cert example.com cert.pem op=Other\n"
        ),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn quoted_windows_path_with_trailing_backslash_and_options() {
    let rules = parse_rules(
        "map-local example.com/assets \"C:\\mocks\\site\\\" fallback status=200\n\
         map-local example.com/dist \"C:\\Program Files\\app\\\" fallback\n",
    );
    assert_eq!(rules.len(), 2);
    let eff = effect(&rules, "example.com", "/assets/app.js");
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/assets".to_string(),
            file: Some(PathBuf::from("C:\\mocks\\site\\")),
            status: 200,
            fallback: true,
        })
    );
    let eff2 = effect(&rules, "example.com", "/dist/index.html");
    assert_eq!(
        eff2.action,
        Some(Action::MapLocal {
            path_prefix: "/dist".to_string(),
            file: Some(PathBuf::from("C:\\Program Files\\app\\")),
            status: 200,
            fallback: true,
        })
    );
}

#[test]
fn quoted_windows_path_with_trailing_backslash_and_comment() {
    let rules =
        parse_rules("map-local example.com/api \"C:\\mocks\\site\\\" # local directory mock\n");
    assert_eq!(rules.len(), 1);
    let eff = effect(&rules, "example.com", "/api/data");
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/api".to_string(),
            file: Some(PathBuf::from("C:\\mocks\\site\\")),
            status: 200,
            fallback: false,
        })
    );
}

#[test]
fn quoted_unc_prefix_preserved() {
    let rules = parse_rules(
        "map-local example.com/share \"\\\\server\\share\\data.json\"\n\
         map-local example.com/dir \"\\\\server\\share\\mock\\\" fallback\n",
    );
    assert_eq!(rules.len(), 2);
    let eff = effect(&rules, "example.com", "/share/data.json");
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/share".to_string(),
            file: Some(PathBuf::from("\\\\server\\share\\data.json")),
            status: 200,
            fallback: false,
        })
    );
    let eff2 = effect(&rules, "example.com", "/dir/test.js");
    assert_eq!(
        eff2.action,
        Some(Action::MapLocal {
            path_prefix: "/dir".to_string(),
            file: Some(PathBuf::from("\\\\server\\share\\mock\\")),
            status: 200,
            fallback: true,
        })
    );
}

#[test]
fn quoted_string_with_escaped_quotes_inside_still_works() {
    let rules =
        parse_rules("replace example.com/api res \"say \\\"hello\\\"\" -> \"say \\\"world\\\"\"\n");
    assert_eq!(rules.len(), 1);
}

#[test]
fn json_rewrite_preserves_object_key_order() {
    let rules = parse_rules("json example.com/api res set /data/count 42\n");
    let eff = effect(&rules, "example.com", "/api");
    assert_eq!(eff.response_json_ops.len(), 1);

    // Keys deliberately non-alphabetical: z, a, m, data, b
    let original = br#"{"z":1,"a":2,"m":3,"data":{"count":0,"extra":true},"b":5}"#;
    let rewritten = apply_json_ops(original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    let text = std::str::from_utf8(&rewritten).unwrap();

    // Verify key order is preserved, not alphabetically sorted (which would put "a" before "z")
    assert_eq!(
        text,
        r#"{"z":1,"a":2,"m":3,"data":{"count":42,"extra":true},"b":5}"#
    );
}

#[test]
fn escaped_quotes_with_colons_and_spaces_not_truncated() {
    let cases = [
        (
            r#"replace example.com/api res "{\"name\": \"Alice\" }" -> "{}""#,
            1,
        ),
        (
            r#"replace example.com/api res "https://api.example.com/ \"v1\" legacy" -> "new""#,
            1,
        ),
        (
            r#"header example.com/api res set X-Custom "Error: \"Not Found\" code=404""#,
            1,
        ),
        (
            r#"query example.com/api set filter "category: \"books\" page=1""#,
            1,
        ),
        (
            r#"replace example.com/api res "path\to: \"sub\" folder" -> "out""#,
            1,
        ),
        (
            r#"json example.com/api res set /log "status: \"ok\" details""#,
            1,
        ),
    ];
    for (line, expected_count) in cases {
        assert!(
            invalid_rule_lines(line).is_empty(),
            "line should have no syntax error: {line}"
        );
        let rules = parse_rules(line);
        assert_eq!(rules.len(), expected_count, "failed for line: {line}");
    }
}

#[test]
fn quoted_windows_path_with_fallback_and_status() {
    let rules = parse_rules(r#"map-local example.com/api "C:\dir\" fallback status=200"#);
    assert_eq!(rules.len(), 1);
    let eff = effect(&rules, "example.com", "/api/foo");
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/api".to_string(),
            file: Some(PathBuf::from(r#"C:\dir\"#)),
            status: 200,
            fallback: true,
        })
    );
}

#[test]
fn json_rewrite_preserves_object_key_order_on_del() {
    // 1. First key deletion: delete "z" from {"z":1, "b":2, "a":3, "m":4}
    // swap_remove would put "m" first -> {"m":4, "b":2, "a":3}
    // shift_remove must preserve relative order -> {"b":2, "a":3, "m":4}
    let rules = parse_rules("json example.com/api res del /z\n");
    let eff = effect(&rules, "example.com", "/api");
    let original = br#"{"z":1,"b":2,"a":3,"m":4}"#;
    let rewritten = apply_json_ops(original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"b":2,"a":3,"m":4}"#
    );

    // 2. Middle key deletion: delete "b" from {"z":1, "b":2, "a":3, "m":4}
    // swap_remove would swap "m" into "b"'s position -> {"z":1, "m":4, "a":3}
    // shift_remove must preserve relative order -> {"z":1, "a":3, "m":4}
    let rules = parse_rules("json example.com/api res del /b\n");
    let eff = effect(&rules, "example.com", "/api");
    let rewritten = apply_json_ops(original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"z":1,"a":3,"m":4}"#
    );

    // 3. Middle key deletion (second middle key "a"): delete "a"
    let rules = parse_rules("json example.com/api res del /a\n");
    let eff = effect(&rules, "example.com", "/api");
    let rewritten = apply_json_ops(original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"z":1,"b":2,"m":4}"#
    );

    // 4. Last key deletion: delete "m" from {"z":1, "b":2, "a":3, "m":4}
    let rules = parse_rules("json example.com/api res del /m\n");
    let eff = effect(&rules, "example.com", "/api");
    let rewritten = apply_json_ops(original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"z":1,"b":2,"a":3}"#
    );

    // 5. Nested object key deletion: delete first key in nested object
    let rules = parse_rules("json example.com/api res del /nested/first\n");
    let eff = effect(&rules, "example.com", "/api");
    let nested_original = br#"{"top_z":1,"nested":{"first":10,"second":20,"third":30},"top_a":2}"#;
    let rewritten = apply_json_ops(nested_original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"top_z":1,"nested":{"second":20,"third":30},"top_a":2}"#
    );

    // 6. Multiple sequential deletions across different positions
    let rules = parse_rules("json example.com/api res del /k1\njson example.com/api res del /k3\n");
    let eff = effect(&rules, "example.com", "/api");
    let multi_original = br#"{"k0":0,"k1":1,"k2":2,"k3":3,"k4":4,"k5":5}"#;
    let rewritten = apply_json_ops(multi_original, &eff.response_json_ops)
        .expect("should succeed")
        .expect("should be modified");
    assert_eq!(
        std::str::from_utf8(&rewritten).unwrap(),
        r#"{"k0":0,"k2":2,"k4":4,"k5":5}"#
    );
}

#[test]
fn query_set_encodes_bare_percent_while_preserving_existing_hex_escapes() {
    let rules = parse_rules(
        "query example.com set discount \"50%\"\n\
         query example.com set path \"a%2Fb%\"\n",
    );
    let eff = effect(&rules, "example.com", "/checkout");
    let rewritten = apply_query_ops("/checkout", &eff.query_ops).expect("query rewritten");
    assert_eq!(rewritten, "/checkout?discount=50%25&path=a%2Fb%25");
}

fn assert_op_scoped_matching_effects(parsed: &[Rule]) {
    let miss = effect_with_ops(
        parsed,
        "api.test",
        "/graphql",
        &[String::from("UnrelatedOp")],
    );
    assert!(miss.action.is_none());
    assert!(miss.delay.is_zero());
    assert!(miss.request_headers.is_empty());
    assert!(miss.response_headers.is_empty());
    assert!(miss.query_ops.is_empty());
    assert!(miss.request_json_ops.is_empty());
    assert!(miss.response_json_ops.is_empty());
    assert!(miss.response_replaces.is_empty());
    assert!(miss.request_replaces.is_empty());

    let hit = effect_with_ops(parsed, "api.test", "/graphql", &[String::from("GetUser")]);
    assert_eq!(hit.response_replaces.len(), 1);
    assert_eq!(
        hit.response_replaces[0],
        ("old val".into(), "new val".into())
    );
    assert_eq!(hit.request_headers.len(), 1);
    assert_eq!(hit.response_headers.len(), 1);
    assert_eq!(hit.query_ops.len(), 2);
    assert_eq!(hit.response_json_ops.len(), 1);
    assert_eq!(hit.request_json_ops.len(), 1);

    let slow_hit = effect_with_ops(
        parsed,
        "api.test",
        "/graphql",
        &[String::from("SlowQueryList")],
    );
    assert_eq!(slow_hit.delay, Duration::from_millis(350));

    let mut_hit = effect_with_ops(
        parsed,
        "api.test",
        "/graphql",
        &[String::from("MutateItem")],
    );
    assert_eq!(
        mut_hit.request_replaces,
        vec![("drop_me".into(), String::new())]
    );
}

#[test]
fn append_quick_rule_with_op_supports_all_eleven_op_capable_kinds_and_rejects_rest() {
    let mut acc = String::new();
    let cases: &[(QuickRule, bool, &str, &str, &str)] = &[
        (QuickRule::Replace, true, "old val", "new val", "GetUser"),
        (QuickRule::Replace, false, "drop_me", "", "op=Mutate*"),
        (
            QuickRule::Remote,
            false,
            "http://127.0.0.1:4000",
            "",
            "GetUser|GetOrg",
        ),
        (QuickRule::Local, false, "/tmp/mock.json", "201", "GetUser"),
        (
            QuickRule::Local,
            true,
            "/tmp/fallback.json",
            "",
            "GetProfile",
        ),
        (QuickRule::Delay, false, "350ms", "", "SlowQuery*"),
        (QuickRule::Break, false, "", "", "UpdateCart"),
        (QuickRule::BreakRes, false, "", "", "Checkout"),
        (QuickRule::Header, false, "X-Env", "staging west", "GetUser"),
        (QuickRule::Header, true, "X-Debug", "", "GetUser"),
        (QuickRule::Query, false, "trace", "1", "GetUser"),
        (QuickRule::Query, false, "legacy", "", "GetUser"),
        (QuickRule::Json, true, "/data/role", "\"admin\"", "GetUser"),
        (QuickRule::Json, false, "/variables/debug", "", "GetUser"),
        (QuickRule::NoCache, false, "", "", "GetFeed"),
        (QuickRule::Block, false, "429", "", "RateTest"),
        (QuickRule::Block, true, "", "", "AbortOp"),
        (
            QuickRule::Hook,
            false,
            "http://127.0.0.1:9000/hook",
            "3000ms",
            "SignOp",
        ),
        (
            QuickRule::Hook,
            true,
            "http://localhost:9000/mutate",
            "both 1500ms",
            "MutateOp",
        ),
    ];

    for &(kind, response, from, to, op) in cases {
        acc = append_quick_rule_with_op(&acc, kind, "api.test/graphql", response, from, to, op)
            .unwrap_or_else(|| panic!("expected Some for {kind:?}"));
    }

    assert!(
        invalid_rule_lines(&acc).is_empty(),
        "generated invalid lines: {:?}\n{acc}",
        invalid_rule_lines(&acc)
    );
    let parsed = parse_rules(&acc);
    assert_eq!(parsed.len(), cases.len());
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::Hook,
            "api.vicanso.dev",
            false,
            "https://remote.vicanso.dev/hook",
            "",
            "",
        )
        .is_none()
    );
    assert_op_scoped_matching_effects(&parsed);

    for (kind, target, from) in [
        (QuickRule::Cors, "*", ""),
        (QuickRule::Throttle, "*", "3g"),
        (QuickRule::Cert, "a.test", "/tmp/a.pem"),
        (QuickRule::Resolve, "a.test", "127.0.0.1"),
    ] {
        assert!(append_quick_rule_with_op("", kind, target, false, from, "", "GetUser").is_none());
    }
}

#[test]
fn resolve_rules_parse_validate_lookup_and_quick_append() {
    let text = "\
resolve a.com 10.0.0.8
dns *.b.com 127.0.0.1:8443
hosts c.com|*.d.com staging.internal port=8080
resolve ipv6.test ::1
resolve ipv6p.test [::1]:8443
resolve ipv6sep.test ::1 9443
resolve local.test localhost:3000
";
    assert_eq!(invalid_rule_lines(text), Vec::<usize>::new());
    let parsed = parse_rules(text);
    assert_eq!(parsed.len(), 7);
    assert_eq!(
        custom_resolve(&parsed, "a.com"),
        Some(("10.0.0.8".into(), None))
    );
    assert_eq!(
        custom_resolve(&parsed, "api.b.com"),
        Some(("127.0.0.1".into(), Some(8443)))
    );
    assert_eq!(custom_resolve(&parsed, "b.com"), None);
    assert_eq!(
        custom_resolve(&parsed, "sub.d.com"),
        Some(("staging.internal".into(), Some(8080)))
    );
    assert_eq!(
        custom_resolve(&parsed, "ipv6.test"),
        Some(("::1".into(), None))
    );
    assert_eq!(
        custom_resolve(&parsed, "ipv6p.test"),
        Some(("::1".into(), Some(8443)))
    );
    assert_eq!(
        custom_resolve(&parsed, "ipv6sep.test"),
        Some(("::1".into(), Some(9443)))
    );
    assert_eq!(
        custom_resolve(&parsed, "local.test"),
        Some(("localhost".into(), Some(3000)))
    );

    let mut combined = parsed.clone();
    combined.extend(parse_rules(
        "map-remote a.com https://other.test\ndelay a.com 10ms",
    ));
    assert_eq!(
        hit_summary(&combined, "a.com", "/hello"),
        "resolve map-remote delay"
    );

    let invalid = "\
resolve a.com/api 1.2.3.4
resolve a.com:443 1.2.3.4
resolve a.com http://1.2.3.4
resolve a.com 999.999.999.999
resolve a.com 1.2.3
resolve a.com 8080
resolve a.com 1.2.3.4:0
resolve a.com 1.2.3.4:80 90
resolve a.com 1.2.3.4 op=GetUser
resolve a.com *
";
    assert_eq!(
        invalid_rule_lines(invalid),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    );

    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Resolve,
            "api.test",
            false,
            "127.0.0.1",
            "8080"
        )
        .as_deref(),
        Some("resolve api.test 127.0.0.1:8080\n")
    );
    assert_eq!(
        append_quick_rule("", QuickRule::Resolve, "api.test", false, "::1", "8443").as_deref(),
        Some("resolve api.test [::1]:8443\n")
    );
    assert_eq!(
        append_quick_rule("", QuickRule::Resolve, "api.test", false, "10.0.0.2", "").as_deref(),
        Some("resolve api.test 10.0.0.2\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Resolve,
            "api.test/v1",
            false,
            "127.0.0.1",
            ""
        ),
        None
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Resolve,
            "api.test:443",
            false,
            "127.0.0.1",
            ""
        ),
        None
    );
}

#[test]
fn upstream_rule_parsing_and_validation() {
    use crate::rules::{Rule, UpstreamTarget};

    let rules_text = "\
upstream a.vicanso.dev http://127.0.0.1:8888
upstream *.vicanso.dev/v1 https://user:p%40ss@proxy.vicanso.dev:8443
upstream socks.vicanso.dev socks5://127.0.0.1:1080
upstream gql.vicanso.dev/graphql socks5h://suser:spass@[::1]:1081 op=PayOp
upstream b.vicanso.dev direct header=X-Env:gray \"body=\\\"ok\\\"\"
";
    assert!(invalid_rule_lines(rules_text).is_empty());
    let parsed = parse_rules(rules_text);
    assert_eq!(parsed.len(), 5);

    let ntlm_rules = "\
upstream ntlm.vicanso.dev ntlm://CORP\\alice:p%40ss@127.0.0.1:8080
upstream upn.vicanso.dev ntlm://alice@corp.vicanso.dev:secret@127.0.0.1:8080
";
    assert!(invalid_rule_lines(ntlm_rules).is_empty());
    let parsed_ntlm = parse_rules(ntlm_rules);
    assert_eq!(parsed_ntlm.len(), 2);
    assert!(matches!(
        &parsed_ntlm[0],
        Rule::Upstream {
            host,
            target: UpstreamTarget::Proxy(url),
            ..
        } if host == "ntlm.vicanso.dev" && url == r"ntlm://CORP\alice:p%40ss@127.0.0.1:8080"
    ));
    assert!(matches!(
        &parsed[0],
        Rule::Upstream {
            host,
            path_prefix,
            target: UpstreamTarget::Proxy(url),
            ..
        } if host == "a.vicanso.dev" && path_prefix == "/" && url == "http://127.0.0.1:8888"
    ));
    assert!(matches!(
        &parsed[1],
        Rule::Upstream {
            host,
            path_prefix,
            target: UpstreamTarget::Proxy(url),
            ..
        } if host == "*.vicanso.dev"
            && path_prefix == "/v1"
            && url == "https://user:p%40ss@proxy.vicanso.dev:8443"
    ));
    assert!(matches!(
        &parsed[4],
        Rule::Upstream {
            host,
            target: UpstreamTarget::Direct,
            cond,
            ..
        } if host == "b.vicanso.dev"
            && cond.header == Some(("X-Env".into(), "gray".into()))
            && cond.body.as_deref() == Some("\"ok\"")
    ));

    let invalid = "\
upstream a.vicanso.dev
upstream a.vicanso.dev 127.0.0.1:8080
upstream a.vicanso.dev ftp://127.0.0.1:21
upstream a.vicanso.dev http://127.0.0.1:0
upstream a.vicanso.dev http://127.0.0.1:8080/badpath
upstream a.vicanso.dev direct unknown=1
upstream a.vicanso.dev http://127.0.0.1:8888 http://127.0.0.1:9999
";
    assert_eq!(invalid_rule_lines(invalid), vec![1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn upstream_rule_matching_hits_and_quick_add() {
    use crate::rules::{
        UpstreamTarget, custom_upstream, custom_upstream_with_req, hit_details_with_req,
    };

    let rules_text = "\
upstream a.vicanso.dev http://127.0.0.1:8888
upstream *.vicanso.dev/v1 https://user:p%40ss@proxy.vicanso.dev:8443
upstream socks.vicanso.dev socks5://127.0.0.1:1080
upstream gql.vicanso.dev/graphql socks5h://suser:spass@[::1]:1081 op=PayOp
upstream b.vicanso.dev direct header=X-Env:gray \"body=\\\"ok\\\"\"
";
    let parsed = parse_rules(rules_text);

    assert_eq!(
        custom_upstream(&parsed, "a.vicanso.dev", "/"),
        Some(UpstreamTarget::Proxy("http://127.0.0.1:8888".into()))
    );
    let ops = vec!["PayOp".to_string()];
    let pay_ctx = ReqMatchCtx::from_ops("gql.vicanso.dev", "/graphql", &ops);
    assert_eq!(
        custom_upstream_with_req(&parsed, &pay_ctx),
        Some(UpstreamTarget::Proxy(
            "socks5h://suser:spass@[::1]:1081".into()
        ))
    );
    let other_ops = vec!["Other".to_string()];
    let other_ctx = ReqMatchCtx::from_ops("gql.vicanso.dev", "/graphql", &other_ops);
    assert_eq!(custom_upstream_with_req(&parsed, &other_ctx), None);

    let b_headers = vec![("X-Env".into(), "gray".into())];
    let b_ctx = ReqMatchCtx {
        host: "b.vicanso.dev",
        path: "/pay",
        headers: &b_headers,
        body: Some(br#"{"status":"ok"}"#),
        ops: &[],
    };
    assert_eq!(
        custom_upstream_with_req(&parsed, &b_ctx),
        Some(UpstreamTarget::Direct)
    );

    let attributed = [crate::rules::AttributedRule {
        group_name: None,
        line_no: 5,
        rule: parsed[4].clone(),
    }];
    let (summary, hits) = hit_details_with_req(&attributed, &b_ctx, true);
    assert_eq!(summary, "upstream");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].verb, "upstream");
    assert_eq!(hits[0].line_no, 5);

    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Upstream,
            "b.vicanso.dev/v1",
            false,
            "DIRECT",
            ""
        )
        .as_deref(),
        Some("upstream b.vicanso.dev/v1 direct\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Upstream,
            "api.vicanso.dev",
            false,
            "HTTPS://proxy.vicanso.dev:8443/",
            ""
        )
        .as_deref(),
        Some("upstream api.vicanso.dev https://proxy.vicanso.dev:8443\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Upstream,
            "ntlm.vicanso.dev",
            false,
            r"ntlm://CORP\alice:secret@127.0.0.1:8080",
            ""
        )
        .as_deref(),
        Some("upstream ntlm.vicanso.dev \"ntlm://CORP\\\\alice:secret@127.0.0.1:8080\"\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Upstream,
            "api.vicanso.dev",
            false,
            "127.0.0.1:8080",
            ""
        ),
        None
    );
}

#[test]
fn ws_replace_rules_parse_match_rewrite_and_record_attributed_hits() {
    use crate::rules::{WsDirection, apply_ws_replace, parse_rules_attributed};
    use crate::session::Direction;

    let text = "\
ws-replace api.vicanso.dev/ws req \"hello world\" -> \"hi earth\"
ws-replace *.vicanso.dev/ws res foo -> bar
ws-replace api.vicanso.dev/ws both drop_me ->
ws-replace other.vicanso.dev both a -> b";
    assert!(invalid_rule_lines(text).is_empty());
    let parsed = parse_rules(text);
    assert_eq!(parsed.len(), 4);
    assert!(matches!(
        &parsed[0],
        Rule::WsReplace {
            host,
            path_prefix,
            direction: WsDirection::Req,
            from,
            to
        } if host == "api.vicanso.dev" && path_prefix == "/ws" && from == "hello world" && to == "hi earth"
    ));
    assert!(matches!(
        &parsed[2],
        Rule::WsReplace {
            direction: WsDirection::Both,
            from,
            to,
            ..
        } if from == "drop_me" && to.is_empty()
    ));

    let attr = parse_rules_attributed(&[], text);
    // Request direction triggers lines 1 and 3
    let (rewritten_req, hits_req) = apply_ws_replace(
        &attr,
        "api.vicanso.dev",
        "/ws/chat",
        Direction::Request,
        "hello world drop_me!",
    )
    .expect("req ws-replace matches");
    assert_eq!(rewritten_req, "hi earth !");
    assert_eq!(hits_req.len(), 2);
    assert_eq!(hits_req[0].verb, "ws-replace");
    assert_eq!(hits_req[0].line_no, 1);
    assert_eq!(hits_req[1].line_no, 3);

    // Response direction triggers lines 2 and 3
    let (rewritten_res, hits_res) = apply_ws_replace(
        &attr,
        "api.vicanso.dev",
        "/ws/chat",
        Direction::Response,
        "foo drop_me",
    )
    .expect("res ws-replace matches");
    assert_eq!(rewritten_res, "bar ");
    assert_eq!(hits_res.len(), 2);
    assert_eq!(hits_res[0].line_no, 2);
    assert_eq!(hits_res[1].line_no, 3);

    // Non-matching text allocates/records nothing
    assert!(
        apply_ws_replace(
            &attr,
            "api.vicanso.dev",
            "/ws/chat",
            Direction::Request,
            "untouched"
        )
        .is_none()
    );

    // QuickRule::WsReplace formatting and op rejection
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::WsReplace,
            "api.vicanso.dev/ws",
            false,
            "ping token",
            "pong token"
        )
        .as_deref(),
        Some("ws-replace api.vicanso.dev/ws req \"ping token\" -> \"pong token\"\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::WsReplace,
            "api.vicanso.dev/ws",
            true,
            "secret",
            ""
        )
        .as_deref(),
        Some("ws-replace api.vicanso.dev/ws res secret -> \"\"\n")
    );
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::WsReplace,
            "api.vicanso.dev/ws",
            false,
            "a",
            "b",
            "GetUser"
        )
        .is_none()
    );
}
