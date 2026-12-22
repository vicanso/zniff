use super::*;

#[test]
fn parses_and_matches_the_first_rule() {
    let rules = parse_rules(
        "\n# comment\nmap-local example.com/api ./a.json\nmap-remote *.other.test/v1 https://remote.test/x\nbreak pay.test/checkout\n",
    );
    assert!(matches!(rules[0], Rule::MapLocal { .. }));
    assert!(rules[0].matches("Example.com", "/api/v2"));
    assert!(!rules[0].matches("example.com", "/other"));
    assert!(rules[1].matches("a.other.test", "/v1"));
    assert!(!rules[1].matches("other.test", "/v1"));
    assert!(rules[2].matches("pay.test", "/checkout/1"));
    assert!(first_match(&rules, "example.com", "/api").is_some());
}

#[test]
fn modifiers_apply_around_the_first_terminal_rule() {
    let rules = parse_rules(
        "\
delay example.com/api 1500ms
header example.com req set X-From zniff
cors example.com
map-local example.com/api ./a.json status=429 delay=1s
header example.com res del Set-Cookie
break example.com/api
",
    );
    let applied = effect(&rules, "example.com", "/api/v1");
    assert_eq!(applied.delay, Duration::from_millis(2500));
    assert!(applied.cors);
    assert_eq!(
        applied.action,
        Some(Action::MapLocal {
            path_prefix: "/api".to_string(),
            file: Some(PathBuf::from("./a.json")),
            status: 429,
            fallback: false,
        })
    );
    assert_eq!(applied.request_headers.len(), 1);
    assert!(matches!(
        &applied.response_headers[0],
        HeaderOp::Remove { name } if name == "Set-Cookie"
    ));
    let capped = effect(&parse_rules("delay example.com 40s"), "example.com", "/");
    assert_eq!(capped.delay, DELAY_CAP);
}

#[test]
fn header_ops_replace_and_remove() {
    let mut headers = vec![
        ("X-From".into(), "old".into()),
        ("Cookie".into(), "a=b".into()),
    ];
    apply_header_ops(
        &mut headers,
        &[
            HeaderOp::Set {
                name: "X-From".into(),
                value: "zniff".into(),
            },
            HeaderOp::Remove {
                name: "Cookie".into(),
            },
        ],
    );
    assert_eq!(headers, vec![("X-From".into(), "zniff".into())]);
}

#[test]
fn replace_keeps_the_rest_of_a_utf8_body() {
    let rules = parse_rules(
        "replace example.com/api res hello -> hi there\nreplace example.com/api req token -> secret\n",
    );
    let applied = effect(&rules, "example.com", "/api");
    assert!(applied.action.is_none());
    assert_eq!(
        applied.response_replaces,
        vec![("hello".into(), "hi there".into())]
    );
    assert_eq!(
        apply_replaces(b"say hello", &applied.response_replaces).as_deref(),
        Some(&b"say hi there"[..])
    );
    assert!(apply_replaces(b"untouched", &applied.response_replaces).is_none());
    assert!(apply_replaces(&[0xff, 0xfe], &applied.response_replaces).is_none());
    let line = append_replace_line("", "example.com/api", true, "hello", "hi there").unwrap();
    assert_eq!(line, "replace example.com/api res hello -> hi there\n");
    assert!(append_replace_line("", "has space", true, "a", "b").is_none());
    assert!(append_replace_line("", "example.com", true, "a -> b", "c").is_none());
    let broken = append_quick_rule(
        "",
        QuickRule::Remote,
        "example.com/api",
        true,
        "not-a-url",
        "",
    );
    assert!(broken.is_none());
    let forwarded = append_quick_rule(
        "",
        QuickRule::Remote,
        "example.com/api",
        true,
        "https://other.test/v1",
        "",
    )
    .unwrap();
    assert_eq!(
        forwarded,
        "map-remote example.com/api https://other.test/v1\n"
    );
    let stopped = append_break_line("", "example.com", "/pay?x=1").unwrap();
    assert_eq!(
        hit_summary(
            &parse_rules(
                "delay example.com 1s\nreplace example.com res a -> b\nbreak example.com\nbreak-res example.com"
            ),
            "example.com",
            "/",
        ),
        "delay replace break"
    );
    assert_eq!(without_break_labels("delay replace break"), "delay replace");
    assert_eq!(without_break_labels("break-res"), "");
    let paused = effect(
        &parse_rules(
            "delay example.com 1s\nheader example.com res set X-Test 1\nbreak example.com",
        ),
        "example.com",
        "/",
    );
    assert!(matches!(paused.action, Some(Action::BreakRequest(_))));
    let kept = without_breaks(paused);
    assert!(kept.action.is_none());
    assert!(!kept.delay.is_zero());
    assert_eq!(kept.response_headers.len(), 1);
    assert_eq!(stopped, "break example.com/pay\n");
    assert!(append_break_line("", "has space", "/pay").is_none());
}

#[test]
fn req_replace_rewrites_the_path_and_query() {
    let rules = parse_rules("replace example.com/api req ?draft=1 -> ?draft=0\n");
    let path = "/api?draft=1";
    assert!(rules[0].matches("example.com", path));
    let applied = effect(&rules, "example.com", path);
    assert_eq!(
        replace_target(path, &applied.request_replaces).as_deref(),
        Some("/api?draft=0")
    );
    assert!(
        replace_target(path, &applied.request_replaces)
            .unwrap()
            .starts_with('/')
    );
    let dropped = effect(
        &parse_rules("replace example.com/api req ?draft=1 -> \n"),
        "example.com",
        path,
    );
    assert_eq!(
        replace_target(path, &dropped.request_replaces).as_deref(),
        Some("/api")
    );
    assert!(replace_target("/keep", &[("/keep".into(), "away".into())]).is_none());
    assert!(!parse_rules("replace /api req ?draft=1 -> ?draft=0")[0].matches("example.com", path));
}

#[test]
fn rules_support_domain_or_and_path_prefix_or() {
    let pattern = combine_rule_pattern("a.test | b.test", "/api | /v2");
    assert_eq!(pattern, "a.test|b.test/api|/v2");
    let rules = parse_rules(&format!("break {pattern}\n"));
    assert!(rules[0].matches("a.test", "/api/v1"));
    assert!(rules[0].matches("b.test", "/v2/items"));
    assert!(!rules[0].matches("c.test", "/api/v1"));
    assert!(!rules[0].matches("a.test", "/other"));
    assert_eq!(combine_rule_pattern("", ""), "*");
    assert_eq!(combine_rule_pattern("example.com", ""), "example.com");
    assert_eq!(combine_rule_pattern("", "/api | /v2"), "*/api|/v2");
    assert_eq!(
        append_quick_rule("", QuickRule::Break, "*", false, "", "").as_deref(),
        Some("break *\n")
    );
    let every = parse_rules("break *\n");
    assert!(every[0].matches("z.test", "/anywhere"));
    let paths_only = parse_rules(&format!("break {}\n", combine_rule_pattern("", "/api")));
    assert!(paths_only[0].matches("z.test", "/api/v1"));
    assert!(!paths_only[0].matches("z.test", "/other"));

    let hdr_set = append_quick_rule(
        "",
        QuickRule::Header,
        "example.com/api",
        true,
        "X-Debug",
        "1",
    )
    .unwrap();
    assert_eq!(hdr_set, "header example.com/api res set X-Debug 1\n");
    let hdr_del = append_quick_rule(
        "",
        QuickRule::Header,
        "example.com/api",
        false,
        "Cookie",
        "",
    )
    .unwrap();
    assert_eq!(hdr_del, "header example.com/api req del Cookie\n");
    let cors = append_quick_rule("", QuickRule::Cors, "example.com", true, "", "").unwrap();
    assert_eq!(cors, "cors example.com\n");
    assert_eq!(
        invalid_rule_lines("break example.com\nbad-rule foo\n# comment\nmap-remote a.com not_url"),
        vec![2, 4]
    );
}

#[test]
fn query_rules_and_quoted_map_local_work() {
    let rules = parse_rules(
        "\
query example.com/api set env staging
query example.com/api set msg \"hello world\"
query example.com/api del debug
map-local example.com/api/mock \"/Users/tree/My Mocks/data.json\" status=201
map-local example.com/api/empty status=503 delay=200ms
replace example.com/api res \"old text\" -> \"new text\"
",
    );
    assert_eq!(rules.len(), 6);
    let eff = effect(&rules, "example.com", "/api/items?debug=1&page=2&env=prod");
    assert_eq!(
        apply_query_ops("/api/items?debug=1&page=2&env=prod", &eff.query_ops).as_deref(),
        Some("/api/items?page=2&env=staging&msg=hello%20world")
    );
    assert_eq!(
        hit_summary(&rules, "example.com", "/api/mock"),
        "query map-local replace"
    );
    let mock_eff = effect(&rules, "example.com", "/api/mock");
    assert_eq!(
        mock_eff.action,
        Some(Action::MapLocal {
            path_prefix: "/api/mock".to_string(),
            file: Some(PathBuf::from("/Users/tree/My Mocks/data.json")),
            status: 201,
            fallback: false,
        })
    );
    let empty_eff = effect(&rules, "example.com", "/api/empty");
    assert_eq!(
        empty_eff.action,
        Some(Action::MapLocal {
            path_prefix: "/api/empty".to_string(),
            file: None,
            status: 503,
            fallback: false,
        })
    );
    assert_eq!(empty_eff.delay, Duration::from_millis(200));
    assert_eq!(
        empty_eff.response_replaces,
        vec![("old text".into(), "new text".into())]
    );

    let mapped = append_map_local_line(
        "",
        "example.com",
        "/v1/user?id=1",
        Some("/tmp/my mock/user.json"),
        Some(200),
    )
    .unwrap();
    assert_eq!(
        mapped,
        "map-local example.com/v1/user \"/tmp/my mock/user.json\"\n"
    );
    let mapped_status =
        append_map_local_line("", "example.com", "/v1/err", None, Some(503)).unwrap();
    assert_eq!(mapped_status, "map-local example.com/v1/err status=503\n");
    let q_set = append_quick_rule(
        "",
        QuickRule::Query,
        "example.com/api",
        false,
        "env",
        "staging",
    )
    .unwrap();
    assert_eq!(q_set, "query example.com/api set env staging\n");
    let q_del =
        append_quick_rule("", QuickRule::Query, "example.com/api", false, "token", "").unwrap();
    assert_eq!(q_del, "query example.com/api del token\n");
}

#[test]
fn throttle_rules_parse_presets_and_directional_rates() {
    let rules = parse_rules(
        "\
throttle example.com/api down=256kbps up=64kbps
throttle example.com/slow 3g
throttle example.com/fast 64kb/s
",
    );
    assert_eq!(rules.len(), 3);
    let eff_api = effect(&rules, "example.com", "/api/v1");
    assert_eq!(eff_api.throttle_down_bps, Some(32_000));
    assert_eq!(eff_api.throttle_up_bps, Some(8_000));
    assert_eq!(hit_summary(&rules, "example.com", "/api/v1"), "throttle");

    let eff_3g = effect(&rules, "example.com", "/slow/item");
    assert_eq!(eff_3g.throttle_down_bps, Some(96_000));
    assert_eq!(eff_3g.throttle_up_bps, Some(32_000));

    let eff_kb = effect(&rules, "example.com", "/fast");
    assert_eq!(eff_kb.throttle_down_bps, Some(64 * 1024));
    assert_eq!(eff_kb.throttle_up_bps, Some(64 * 1024));

    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Throttle,
            "example.com/api",
            false,
            "256kbps",
            "64kbps"
        )
        .as_deref(),
        Some("throttle example.com/api down=256kbps up=64kbps\n")
    );
    assert_eq!(
        append_quick_rule("", QuickRule::Throttle, "example.com", false, "3g", "").as_deref(),
        Some("throttle example.com 3g\n")
    );
    assert!(
        append_quick_rule("", QuickRule::Throttle, "example.com", false, "invalid", "").is_none()
    );
}

#[test]
fn cert_rules_parse_and_match_hosts() {
    let rules = parse_rules(
        "\
cert *.example.com \"/tmp/my certs/fullchain.pem\" \"/tmp/my certs/privkey.key\"
cert single.test /tmp/bundle.pem
",
    );
    assert_eq!(rules.len(), 2);
    assert_eq!(
        custom_cert(&rules, "api.example.com"),
        Some((
            PathBuf::from("/tmp/my certs/fullchain.pem"),
            Some(PathBuf::from("/tmp/my certs/privkey.key"))
        ))
    );
    assert_eq!(
        custom_cert(&rules, "single.test"),
        Some((PathBuf::from("/tmp/bundle.pem"), None))
    );
    assert_eq!(custom_cert(&rules, "other.test"), None);
    assert_eq!(hit_summary(&rules, "api.example.com", "/v1/orders"), "cert");

    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Cert,
            "*.example.com/v1",
            false,
            "/tmp/my certs/fullchain.pem",
            "/tmp/my certs/privkey.key",
        )
        .as_deref(),
        Some("cert *.example.com \"/tmp/my certs/fullchain.pem\" \"/tmp/my certs/privkey.key\"\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Cert,
            "single.test",
            false,
            "/tmp/bundle.pem",
            "",
        )
        .as_deref(),
        Some("cert single.test /tmp/bundle.pem\n")
    );
}

#[test]
fn json_rules_set_and_remove_by_pointer_or_dot_path() {
    let rules = parse_rules(
        "\
json example.com/api res set /data/enabled true
json example.com/api res set items[0].price 19.5
json example.com/api res set $.meta.tier \"pro\"
json example.com/api res del /data/secret
json example.com/api req set user.roles [\"admin\",\"ops\"]
",
    );
    assert_eq!(rules.len(), 5);
    assert_eq!(hit_summary(&rules, "example.com", "/api/v1"), "json");
    let eff = effect(&rules, "example.com", "/api/v1");
    assert_eq!(eff.response_json_ops.len(), 4);
    assert_eq!(eff.request_json_ops.len(), 1);

    let res_body =
        br#"{"data":{"enabled":false,"secret":"tok"},"items":[{"price":10},{"price":20}]}"#;
    let rewritten = apply_json_ops(res_body, &eff.response_json_ops)
        .unwrap()
        .unwrap();
    let val: serde_json::Value = serde_json::from_slice(&rewritten).unwrap();
    assert_eq!(val["data"]["enabled"], serde_json::json!(true));
    assert!(val["data"].get("secret").is_none());
    assert_eq!(val["items"][0]["price"], serde_json::json!(19.5));
    assert_eq!(val["meta"]["tier"], serde_json::json!("pro"));

    let req_body = br#"{}"#;
    let req_rewritten = apply_json_ops(req_body, &eff.request_json_ops)
        .unwrap()
        .unwrap();
    let req_val: serde_json::Value = serde_json::from_slice(&req_rewritten).unwrap();
    assert_eq!(
        req_val["user"]["roles"],
        serde_json::json!(["admin", "ops"])
    );

    // Non-JSON body returns Err with a clear reason
    assert_eq!(
        apply_json_ops(b"<html>not json</html>", &eff.response_json_ops),
        Err("non-JSON body")
    );

    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Json,
            "example.com/api",
            true,
            "/data/enabled",
            "true",
        )
        .as_deref(),
        Some("json example.com/api res set /data/enabled true\n")
    );
    assert_eq!(
        append_quick_rule(
            "",
            QuickRule::Json,
            "example.com/api",
            true,
            "/data/secret",
            "",
        )
        .as_deref(),
        Some("json example.com/api res del /data/secret\n")
    );
}

#[test]
fn graphql_op_rules_narrow_terminal_matching() {
    let rules = parse_rules(
        "\
map-local example.com/graphql ./cart.json op=GetCart|UpdateCart
map-remote example.com/graphql https://staging.test/graphql op=Checkout*
break example.com/graphql op=PlaceOrder
break-res example.com/graphql op=anonymous
",
    );
    assert_eq!(rules.len(), 4);
    assert!(has_op_rules(&rules, "example.com", "/graphql"));
    assert!(!has_op_rules(&rules, "other.com", "/graphql"));
    // Without ops, op-scoped rules do not match
    assert!(effect(&rules, "example.com", "/graphql").action.is_none());

    let cart_eff = effect_with_ops(
        &rules,
        "example.com",
        "/graphql",
        &["UpdateCart".to_string()],
    );
    assert_eq!(
        cart_eff.action,
        Some(Action::MapLocal {
            path_prefix: "/graphql".to_string(),
            file: Some(PathBuf::from("./cart.json")),
            status: 200,
            fallback: false,
        })
    );
    assert_eq!(
        hit_summary_with_ops(&rules, "example.com", "/graphql", &["GetCart".to_string()]),
        "map-local"
    );

    let remote_eff = effect_with_ops(
        &rules,
        "example.com",
        "/graphql",
        &["CheckoutSession".to_string()],
    );
    assert_eq!(
        remote_eff.action,
        Some(Action::MapRemote {
            url: "https://staging.test/graphql".to_string(),
            path_prefix: "/graphql".to_string(),
        })
    );

    let break_eff = effect_with_ops(
        &rules,
        "example.com",
        "/graphql",
        &["PlaceOrder".to_string()],
    );
    assert_eq!(
        break_eff.action,
        Some(Action::BreakRequest(BreakCondition::default()))
    );

    let break_res_eff = effect_with_ops(
        &rules,
        "example.com",
        "/graphql",
        &["anonymous".to_string()],
    );
    assert_eq!(
        break_res_eff.action,
        Some(Action::BreakResponse(BreakCondition::default()))
    );
}

#[test]
fn parses_client_cert_rules_and_matches_hosts() {
    let rules = parse_rules(
        "client-cert *.corp.internal /tmp/client.crt /tmp/client.key\n\
         mtls api.partner.test \"/tmp/my bundle/partner.pem\"\n",
    );
    assert_eq!(rules.len(), 2);
    assert_eq!(
        custom_client_cert(&rules, "svc.corp.internal"),
        Some((
            PathBuf::from("/tmp/client.crt"),
            Some(PathBuf::from("/tmp/client.key")),
        ))
    );
    assert_eq!(
        custom_client_cert(&rules, "api.partner.test"),
        Some((PathBuf::from("/tmp/my bundle/partner.pem"), None))
    );
    assert_eq!(custom_client_cert(&rules, "other.example.com"), None);
    assert_eq!(
        hit_summary_with_ops(&rules, "svc.corp.internal", "/v1/health", &[]),
        "client-cert"
    );

    let appended = append_quick_rule(
        "",
        QuickRule::Cert,
        "mtls.example.com/v1",
        true,
        "/tmp/client.pem",
        "/tmp/client.key",
    )
    .unwrap();
    assert_eq!(
        appended,
        "client-cert mtls.example.com /tmp/client.pem /tmp/client.key\n"
    );
}

#[test]
fn map_local_directory_resolves_files_index_and_blocks_traversal() {
    let dir = std::env::temp_dir().join(format!("zniff-mapdir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dist = dir.join("dist");
    std::fs::create_dir_all(dist.join("js")).unwrap();
    std::fs::write(dist.join("index.html"), b"<h1>root</h1>").unwrap();
    std::fs::write(dist.join("js/app.js"), b"console.log(1)").unwrap();
    std::fs::write(dist.join("js/hello world.js"), b"console.log(2)").unwrap();
    let outside = dir.join("secret.txt");
    std::fs::write(&outside, b"top-secret").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, dist.join("evil.txt")).unwrap();
        std::os::unix::fs::symlink(&dir, dist.join("evil_dir")).unwrap();
    }

    let rules = parse_rules(&format!(
        "map-local example.com/assets \"{}\" fallback\n",
        dist.display()
    ));
    assert_eq!(rules.len(), 1);
    let eff = effect(&rules, "example.com", "/assets/js/app.js");
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/assets".to_string(),
            file: Some(dist.clone()),
            status: 200,
            fallback: true,
        })
    );

    let root_index = resolve_map_local_target(Some(&dist), "/assets", "/assets?v=1")
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&root_index).unwrap(), b"<h1>root</h1>");

    let js_file = resolve_map_local_target(Some(&dist), "/assets", "/assets/js/app.js?ts=9")
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&js_file).unwrap(), b"console.log(1)");

    let encoded = resolve_map_local_target(Some(&dist), "/assets", "/assets/js/hello%20world.js")
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&encoded).unwrap(), b"console.log(2)");

    // Missing file inside directory returns NotFound
    assert!(matches!(
        resolve_map_local_target(Some(&dist), "/assets", "/assets/js/missing.js"),
        Err(MapLocalError::NotFound(_))
    ));

    // Directory traversal (raw or percent-encoded) is blocked with Traversal
    for bad in [
        "/assets/../secret.txt",
        "/assets/%2e%2e/secret.txt",
        "/assets/js/..%2f..%2fsecret.txt",
        "/assets/\\..\\secret.txt",
    ] {
        assert!(
            matches!(
                resolve_map_local_target(Some(&dist), "/assets", bad),
                Err(MapLocalError::Traversal)
            ),
            "expected Traversal for {bad}"
        );
    }

    #[cfg(unix)]
    {
        assert!(matches!(
            resolve_map_local_target(Some(&dist), "/assets", "/assets/evil.txt"),
            Err(MapLocalError::Traversal)
        ));
        assert!(matches!(
            resolve_map_local_target(Some(&dist), "/assets", "/assets/evil_dir/secret.txt"),
            Err(MapLocalError::Traversal)
        ));
    }

    let quick_fb = append_quick_rule(
        "",
        QuickRule::Local,
        "example.com/assets",
        true,
        "./dist",
        "",
    )
    .unwrap();
    assert_eq!(quick_fb, "map-local example.com/assets ./dist fallback\n");

    // Windows paths with unescaped backslashes inside double quotes stay intact
    let win_rules = parse_rules(
        "map-local example.com/assets \"C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\zniff-mapdir-8100\\dist\" fallback\n",
    );
    assert_eq!(
        effect(&win_rules, "example.com", "/assets/js/app.js").action,
        Some(Action::MapLocal {
            path_prefix: "/assets".to_string(),
            file: Some(PathBuf::from(
                "C:\\Users\\RUNNER~1\\AppData\\Local\\Temp\\zniff-mapdir-8100\\dist"
            )),
            status: 200,
            fallback: true,
        })
    );

    let _ = std::fs::remove_dir_all(&dir);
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

    // no-cache strips conditional request headers and sets no-cache on req & res
    let eff = effect(&rules, "example.com", "/api/items");
    assert!(eff.action.is_none());
    assert_eq!(hit_summary(&rules, "example.com", "/api/items"), "no-cache");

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

    // block default 403
    let block_default = effect(&rules, "ads.example.com", "/track/pixel");
    assert_eq!(
        block_default.action,
        Some(Action::Block {
            drop_conn: false,
            status: 403,
        })
    );
    assert_eq!(
        hit_summary(&rules, "ads.example.com", "/track/pixel"),
        "block"
    );

    // block custom status
    let block_451 = effect(&rules, "api.example.com", "/ban/check");
    assert_eq!(
        block_451.action,
        Some(Action::Block {
            drop_conn: false,
            status: 451,
        })
    );

    // block drop
    let block_drop = effect(&rules, "bad.example.com", "/v1/ping");
    assert_eq!(
        block_drop.action,
        Some(Action::Block {
            drop_conn: true,
            status: 403,
        })
    );

    // GraphQL op-scoped no-cache and block
    let gql_get = effect_with_ops(&rules, "example.com", "/graphql", &["GetUser".to_string()]);
    assert!(gql_get.action.is_none());
    assert!(!gql_get.request_headers.is_empty());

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
            status: 403,
        })
    );

    // QuickRule helpers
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

    // Non-matching GraphQL op should not match any of the op-scoped rules.
    let miss = effect_with_ops(
        &parsed,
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

    // Matching GraphQL op activates op-scoped rules cleanly.
    let hit = effect_with_ops(&parsed, "api.test", "/graphql", &[String::from("GetUser")]);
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
        &parsed,
        "api.test",
        "/graphql",
        &[String::from("SlowQueryList")],
    );
    assert_eq!(slow_hit.delay, Duration::from_millis(350));

    // Empty replacement (`to == ""`) with `op=` parses `to` as empty string, not `"op=..."`.
    let mut_hit = effect_with_ops(
        &parsed,
        "api.test",
        "/graphql",
        &[String::from("MutateItem")],
    );
    assert_eq!(
        mut_hit.request_replaces,
        vec![("drop_me".into(), String::new())]
    );

    // Non-op kinds reject non-empty `op`.
    assert!(
        append_quick_rule_with_op("", QuickRule::Cors, "*", false, "", "", "GetUser").is_none()
    );
    assert!(
        append_quick_rule_with_op("", QuickRule::Throttle, "*", false, "3g", "", "GetUser")
            .is_none()
    );
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::Cert,
            "a.test",
            false,
            "/tmp/a.pem",
            "",
            "GetUser"
        )
        .is_none()
    );
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::Resolve,
            "a.test",
            false,
            "127.0.0.1",
            "",
            "GetUser"
        )
        .is_none()
    );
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
fn hook_rules_enforce_loopback_urls_and_parse_phase_timeout_and_op() {
    assert!(parse_rules("webhook api.vicanso.dev/v1 http://evil.vicanso.dev/hook").is_empty());
    assert!(parse_rules("webhook api.vicanso.dev/v1 https://127.0.0.1:9000/hook").is_empty());
    assert!(parse_rules("webhook api.vicanso.dev/v1 http://10.0.0.1:9000/hook").is_empty());

    // ADR-0001: legacy `hook` keyword, `@id` script targets, and `mode=preview` are rejected.
    let legacy_lines = "\
hook api.vicanso.dev/v1 http://127.0.0.1:9100/mutate req
webhook api.vicanso.dev/v1 @biz-crypto both timeout=60ms
webhook api.vicanso.dev/v1/enc http://127.0.0.1:9300/dec res mode=preview timeout=1500ms";
    assert!(parse_rules(legacy_lines).is_empty());
    assert_eq!(invalid_rule_lines(legacy_lines), vec![1, 2, 3]);
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::Hook,
            "api.vicanso.dev",
            false,
            "@orders",
            "",
            ""
        )
        .is_none()
    );
    assert!(
        append_quick_rule_with_op(
            "",
            QuickRule::Hook,
            "api.vicanso.dev",
            true,
            "http://127.0.0.1:9300/dec",
            "mode=preview",
            ""
        )
        .is_none()
    );

    let parsed = parse_rules(
        "webhook api.vicanso.dev/v1 http://127.0.0.1:9100/mutate req timeout=750ms op=Login\n\
         webhook api.vicanso.dev/v2 http://localhost:9200 res\n\
         webhook api.vicanso.dev/v3 http://[::1]:9300/decode",
    );
    assert_eq!(parsed.len(), 3);
    assert_eq!(
        parsed[0],
        Rule::Hook {
            host: "api.vicanso.dev".into(),
            path_prefix: "/v1".into(),
            target: HookTarget::Http("http://127.0.0.1:9100/mutate".into()),
            phase: HookPhase::Request,
            mode: HookMode::Mutate,
            timeout: Duration::from_millis(750),
            cond: ReqCond {
                op: Some("Login".into()),
                ..ReqCond::default()
            },
        }
    );
    assert_eq!(
        parsed[1],
        Rule::Hook {
            host: "api.vicanso.dev".into(),
            path_prefix: "/v2".into(),
            target: HookTarget::Http("http://localhost:9200/".into()),
            phase: HookPhase::Response,
            mode: HookMode::Mutate,
            timeout: Duration::from_secs(2),
            cond: ReqCond::default(),
        }
    );
    assert_eq!(
        parsed[2],
        Rule::Hook {
            host: "api.vicanso.dev".into(),
            path_prefix: "/v3".into(),
            target: HookTarget::Http("http://[::1]:9300/decode".into()),
            phase: HookPhase::Both,
            mode: HookMode::Mutate,
            timeout: Duration::from_secs(2),
            cond: ReqCond::default(),
        }
    );
    assert_eq!(
        hit_summary_with_ops(&parsed, "api.vicanso.dev", "/v1/auth", &["Login".into()]),
        "webhook"
    );
    assert!(has_request_hooks(&parsed, "api.vicanso.dev", "/v1/auth"));
    assert!(!has_request_hooks(&parsed, "api.vicanso.dev", "/v2/auth"));

    let proto_rules = parse_rules(
        "proto grpc.vicanso.dev/vicanso.user.v1.UserService \"/tmp/my protos\" req=GetUserReq res=GetUserReply",
    );
    assert_eq!(proto_rules.len(), 1);
    assert!(
        hit_summary(
            &proto_rules,
            "grpc.vicanso.dev",
            "/vicanso.user.v1.UserService/GetUser"
        )
        .is_empty()
    );
    let specs = proto_specs(
        &proto_rules,
        "grpc.vicanso.dev",
        "/vicanso.user.v1.UserService/GetUser",
    );
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].schema_path, PathBuf::from("/tmp/my protos"));
    assert_eq!(specs[0].req_type.as_deref(), Some("GetUserReq"));
    assert_eq!(specs[0].res_type.as_deref(), Some("GetUserReply"));
}

#[test]
fn attributed_rules_track_source_group_lines_and_cap_at_eight() {
    let workspace =
        "\n# comment\nreplace api.test/v1 res foo -> bar\nheader api.test/v1 res set X-A 1";
    let groups = vec![
        crate::config::RuleGroup {
            name: "disabled".into(),
            enabled: false,
            rules: "delay api.test/v1 100ms".into(),
        },
        crate::config::RuleGroup {
            name: "mock".into(),
            enabled: true,
            rules: "# group comment\nmap-local api.test/v1 status=201\nblock api.test/v1 403\ndelay api.test/v1 200ms".into(),
        },
    ];
    let attributed = parse_rules_attributed(&groups, workspace);
    let (summary, hits) = hit_details_with_ops(&attributed, "api.test", "/v1/orders", &[], true);
    assert_eq!(summary, "replace header map-local delay");
    assert_eq!(
        hits,
        vec![
            crate::session::RuleHit {
                group_name: None,
                line_no: 3,
                verb: "replace".into(),
            },
            crate::session::RuleHit {
                group_name: None,
                line_no: 4,
                verb: "header".into(),
            },
            crate::session::RuleHit {
                group_name: Some("mock".into()),
                line_no: 2,
                verb: "map-local".into(),
            },
            crate::session::RuleHit {
                group_name: Some("mock".into()),
                line_no: 4,
                verb: "delay".into(),
            },
        ]
    );

    // No match -> empty vec (zero heap allocation)
    let (empty_summary, empty_hits) =
        hit_details_with_ops(&attributed, "other.test", "/", &[], true);
    assert!(empty_summary.is_empty());
    assert!(empty_hits.is_empty());
    assert_eq!(empty_hits.capacity(), 0);

    // Cap at MAX_RULE_HITS (8)
    let many_rules: String = (1..=12)
        .map(|i| format!("header api.test/v1 res set X-H{i} {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let many_attr = parse_rules_attributed(&[], &many_rules);
    let (many_summary, many_hits) =
        hit_details_with_ops(&many_attr, "api.test", "/v1/cap", &[], true);
    assert_eq!(many_summary, "header");
    assert_eq!(many_hits.len(), crate::session::MAX_RULE_HITS);
    assert_eq!(many_hits[0].line_no, 1);
    assert_eq!(many_hits[7].line_no, 8);
}

#[test]
fn dry_run_rules_counts_matching_flows_including_graphql_ops_and_samples() {
    let mut session = crate::session::Session::default();
    let open_flow = |s: &mut crate::session::Session, host: &str, path: &str, body: &[u8]| {
        let id = s.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "POST".into(),
            host: host.into(),
            path: path.into(),
            url: format!("https://{host}{path}"),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        if !body.is_empty() {
            s.append_body(id, crate::session::Direction::Request, body);
        }
        id
    };
    open_flow(&mut session, "api.example.com", "/v1/a", b"");
    open_flow(&mut session, "api.example.com", "/v1/b", b"");
    open_flow(&mut session, "api.example.com", "/v1/c", b"");
    open_flow(&mut session, "api.example.com", "/v1/d", b"");
    open_flow(
        &mut session,
        "gql.example.com",
        "/graphql",
        br#"{"operationName":"GetUser","query":"query GetUser { user { id } }"}"#,
    );

    let matched = dry_run_rules("delay api.example.com/v1 200ms", session.iter());
    assert_eq!(matched.rule_count, 1);
    assert_eq!(matched.total_flows, 5);
    assert_eq!(matched.matched_flows, 4);
    assert_eq!(
        matched.sample_targets,
        vec![
            "api.example.com/v1/a",
            "api.example.com/v1/b",
            "api.example.com/v1/c",
        ]
    );

    let gql = dry_run_rules(
        "header gql.example.com/graphql res set X-Gql 1 op=GetUser",
        session.iter(),
    );
    assert_eq!(gql.matched_flows, 1);
    assert_eq!(gql.sample_targets, vec!["gql.example.com/graphql"]);

    let none = dry_run_rules("block missing.example.com 403", session.iter());
    assert_eq!(none.rule_count, 1);
    assert_eq!(none.total_flows, 5);
    assert_eq!(none.matched_flows, 0);
    assert!(none.sample_targets.is_empty());

    let empty = dry_run_rules("# only comment", session.iter());
    assert_eq!(empty.rule_count, 0);
    assert_eq!(empty.total_flows, 0);
    assert_eq!(empty.matched_flows, 0);
}

#[test]
fn conditional_break_parses_header_body_op_and_rejects_invalid() {
    let rules = parse_rules(
        r#"
        break api.example.com/v1 header=X-Debug:1 body=error op=UpdateUser
        break-res api.example.com/v1 "header=Content-Type:application/json" "body=invalid token"
        break api.example.com/v2 header=X-Trace
        "#,
    );
    assert_eq!(rules.len(), 3);
    assert_eq!(
        rules[0],
        Rule::Break {
            host: "api.example.com".into(),
            path_prefix: "/v1".into(),
            cond: ReqCond {
                op: Some("UpdateUser".into()),
                header: Some(("X-Debug".into(), "1".into())),
                body: Some("error".into()),
            },
        }
    );
    assert_eq!(
        rules[1],
        Rule::BreakResponse {
            host: "api.example.com".into(),
            path_prefix: "/v1".into(),
            req_cond: ReqCond::default(),
            cond: BreakCondition {
                header: Some(("Content-Type".into(), "application/json".into())),
                body: Some("invalid token".into()),
            },
        }
    );
    assert_eq!(
        rules[2],
        Rule::Break {
            host: "api.example.com".into(),
            path_prefix: "/v2".into(),
            cond: ReqCond {
                op: None,
                header: Some(("X-Trace".into(), String::new())),
                body: None,
            },
        }
    );

    assert!(has_request_body_break(
        &rules,
        "api.example.com",
        "/v1/users"
    ));
    assert!(!has_request_body_break(
        &rules,
        "api.example.com",
        "/v2/users"
    ));
    assert!(!has_request_body_break(
        &rules,
        "other.example.com",
        "/v1/users"
    ));

    // Invalid / duplicate options must be rejected.
    assert!(parse_rules("break api.example.com header=").is_empty());
    assert!(parse_rules("break api.example.com body=").is_empty());
    assert!(parse_rules("break api.example.com header=A:1 header=B:2").is_empty());
    assert!(parse_rules("break api.example.com body=a body=b").is_empty());
    assert!(parse_rules("break api.example.com unknown=1").is_empty());
}

#[test]
fn break_condition_matches_headers_and_body_within_cap() {
    let cond = BreakCondition {
        header: Some(("x-env".into(), "staging".into())),
        body: Some("ERR_TIMEOUT".into()),
    };
    let headers = vec![("X-Env".into(), "us-STAGING-1".into())];
    assert!(cond.matches_headers(&headers));
    assert!(!cond.matches_headers(&[("X-Env".into(), "prod".into())]));
    assert!(cond.matches_body(br#"{"code":"ERR_TIMEOUT"}"#));
    assert!(!cond.matches_body(br#"{"code":"OK"}"#));

    // Substring past BODY_CAP (1 MB) is ignored.
    let mut oversized = vec![b'a'; crate::session::BODY_CAP];
    oversized.extend_from_slice(b"ERR_TIMEOUT");
    assert!(!cond.matches_body(&oversized));

    // Header presence-only match (empty value).
    let presence = BreakCondition {
        header: Some(("X-Trace".into(), String::new())),
        body: None,
    };
    assert!(presence.matches_headers(&[("x-trace".into(), "any-val".into())]));
    assert!(!presence.matches_headers(&[("X-Other".into(), "1".into())]));
}

#[test]
fn quick_add_break_formats_conditional_header_and_body_and_roundtrips() {
    let line = append_quick_rule_with_op(
        "",
        QuickRule::Break,
        "api.example.com/pay",
        false,
        "X-Debug:1",
        "insufficient funds",
        "Charge",
    )
    .expect("quick break line");
    assert_eq!(
        line.trim(),
        r#"break api.example.com/pay header=X-Debug:1 "body=insufficient funds" op=Charge"#
    );
    let parsed = parse_rules(&line);
    assert_eq!(parsed.len(), 1);
    assert!(invalid_rule_lines(&line).is_empty());

    let res_line = append_quick_rule_with_op(
        "",
        QuickRule::BreakRes,
        "api.example.com/pay",
        false,
        "Content-Type:json",
        "error",
        "",
    )
    .expect("quick break-res line");
    assert_eq!(
        res_line.trim(),
        "break-res api.example.com/pay header=Content-Type:json body=error"
    );
    assert_eq!(parse_rules(&res_line).len(), 1);
}

#[test]
fn delay_directional_and_body_header_conditions_parse_and_evaluate() {
    let rules = parse_rules(
        r#"
        delay api.vicanso.dev/rpc 1500ms body=createOrder
        delay api.vicanso.dev/rpc res 2s "body=\"method\":\"order.pay\"" header=X-Env:gray op=PayOrder
        delay api.vicanso.dev/rpc 500ms res body=ok
        "#,
    );
    assert_eq!(rules.len(), 3);
    assert_eq!(
        rules[0],
        Rule::Delay {
            host: "api.vicanso.dev".into(),
            path_prefix: "/rpc".into(),
            response: false,
            delay: Duration::from_millis(1500),
            cond: ReqCond {
                op: None,
                header: None,
                body: Some("createOrder".into()),
            },
        }
    );
    assert_eq!(
        rules[1],
        Rule::Delay {
            host: "api.vicanso.dev".into(),
            path_prefix: "/rpc".into(),
            response: true,
            delay: Duration::from_secs(2),
            cond: ReqCond {
                op: Some("PayOrder".into()),
                header: Some(("X-Env".into(), "gray".into())),
                body: Some("\"method\":\"order.pay\"".into()),
            },
        }
    );
    assert_eq!(
        rules[2],
        Rule::Delay {
            host: "api.vicanso.dev".into(),
            path_prefix: "/rpc".into(),
            response: true,
            delay: Duration::from_millis(500),
            cond: ReqCond {
                op: None,
                header: None,
                body: Some("ok".into()),
            },
        }
    );

    let miss = effect_with_req(
        &rules,
        &ReqMatchCtx {
            host: "api.vicanso.dev",
            path: "/rpc",
            headers: &[],
            body: Some(br#"{"method":"ping"}"#),
            ops: &[],
        },
    );
    assert!(miss.delay.is_zero());
    assert!(miss.response_delay.is_zero());

    let req_hit = effect_with_req(
        &rules,
        &ReqMatchCtx {
            host: "api.vicanso.dev",
            path: "/rpc",
            headers: &[],
            body: Some(br#"{"action":"createOrder"}"#),
            ops: &[],
        },
    );
    assert_eq!(req_hit.delay, Duration::from_millis(1500));
    assert!(req_hit.response_delay.is_zero());

    let res_hit = effect_with_req(
        &rules,
        &ReqMatchCtx {
            host: "api.vicanso.dev",
            path: "/rpc",
            headers: &[("X-Env".into(), "canary-GRAY-1".into())],
            body: Some(br#"{"method":"order.pay","status":"ok"}"#),
            ops: &["PayOrder".into()],
        },
    );
    assert!(res_hit.delay.is_zero());
    assert_eq!(res_hit.response_delay, Duration::from_millis(2500));

    // Invalid delay variants must be rejected.
    assert!(parse_rules("delay api.vicanso.dev/rpc req").is_empty());
    assert!(parse_rules("delay api.vicanso.dev/rpc req res 100ms").is_empty());
    assert!(parse_rules("delay api.vicanso.dev/rpc 100ms 200ms").is_empty());
    assert!(parse_rules("delay api.vicanso.dev/rpc 100ms body=").is_empty());
    assert!(parse_rules("delay api.vicanso.dev/rpc 100ms body=a body=b").is_empty());
}

#[test]
fn request_body_and_header_conditions_across_all_twelve_rules() {
    let text = r#"
        map-local api.vicanso.dev/rpc status=201 body=createUser header=X-Env:dev
        map-remote api.vicanso.dev/proxy https://staging.vicanso.dev/rpc req-body=forwardMe req-header=X-Route
        break api.vicanso.dev/rpc body=inspectMe header=X-Debug:1 op=InspectOp
        break-res api.vicanso.dev/rpc header=Content-Type:json body=errMsg req-body=triggerRes req-header=X-Req:yes op=ResOp
        block api.vicanso.dev/rpc status=451 body=blockedItem
        replace api.vicanso.dev/rpc res old -> new body=swapMe
        replace api.vicanso.dev/rpc req secret -> "" body=redactMe
        json api.vicanso.dev/rpc res set /meta {"note": "body=literal"} "body=real match"
        header api.vicanso.dev/rpc req set X-Tag "body=val" body=actual
        header api.vicanso.dev/rpc req set X-Keep body=1
        query api.vicanso.dev/rpc set env=gray body=withQuery header=X-Q:1
        no-cache api.vicanso.dev/rpc body=freshOnly
        webhook api.vicanso.dev/rpc http://127.0.0.1:9001/hook req body=hookMe
    "#;
    assert_eq!(invalid_rule_lines(text), Vec::<usize>::new());
    let rules = parse_rules(text);
    assert_eq!(rules.len(), 13);

    match &rules[3] {
        Rule::BreakResponse { req_cond, cond, .. } => {
            assert_eq!(req_cond.op.as_deref(), Some("ResOp"));
            assert_eq!(req_cond.body.as_deref(), Some("triggerRes"));
            assert_eq!(req_cond.header, Some(("X-Req".into(), "yes".into())));
            assert_eq!(cond.header, Some(("Content-Type".into(), "json".into())));
            assert_eq!(cond.body.as_deref(), Some("errMsg"));
        }
        other => panic!("expected BreakResponse, got {other:?}"),
    }

    match &rules[6] {
        Rule::Replace { to, cond, .. } => {
            assert_eq!(to, "");
            assert_eq!(cond.body.as_deref(), Some("redactMe"));
        }
        other => panic!("expected Replace, got {other:?}"),
    }

    match &rules[7] {
        Rule::Json { value, cond, .. } => {
            assert_eq!(*value, serde_json::json!({"note": "body=literal"}));
            assert_eq!(cond.body.as_deref(), Some("real match"));
        }
        other => panic!("expected Json, got {other:?}"),
    }

    match &rules[8] {
        Rule::Header { value, cond, .. } => {
            assert_eq!(value, "body=val");
            assert_eq!(cond.body.as_deref(), Some("actual"));
        }
        other => panic!("expected Header, got {other:?}"),
    }

    match &rules[9] {
        Rule::Header { value, cond, .. } => {
            assert_eq!(value, "body=1");
            assert_eq!(cond.body, None);
        }
        other => panic!("expected Header without trailing cond, got {other:?}"),
    }

    assert!(has_request_body_cond(&rules, "api.vicanso.dev", "/rpc"));
    assert!(!has_request_body_cond(&rules, "other.vicanso.dev", "/rpc"));

    let eff = effect_with_req(
        &rules,
        &ReqMatchCtx {
            host: "api.vicanso.dev",
            path: "/rpc",
            headers: &[("X-Q".into(), "1".into()), ("X-Tag".into(), "0".into())],
            body: Some(br#"{"msg":"real match","k":"actual","f":"withQuery","c":"freshOnly","h":"hookMe"}"#),
            ops: &[],
        },
    );
    assert!(eff.action.is_none());
    assert_eq!(eff.response_json_ops.len(), 1);
    assert_eq!(eff.request_headers.len(), 6);
    assert!(eff.request_headers.iter().any(
        |op| matches!(op, HeaderOp::Set { name, value } if name == "X-Tag" && value == "body=val")
    ));
    assert!(eff.request_headers.iter().any(
        |op| matches!(op, HeaderOp::Set { name, value } if name == "X-Keep" && value == "body=1")
    ));
    assert!(
        eff.request_headers
            .iter()
            .any(|op| matches!(op, HeaderOp::Set { name, .. } if name == "Cache-Control"))
    );
    assert_eq!(eff.query_ops.len(), 1);
    assert_eq!(eff.hooks.len(), 1);
}

#[test]
fn req_match_ctx_overflow_and_conditional_break_slot() {
    let rules = parse_rules(
        "break api.vicanso.dev/rpc body=abort\n\
         map-local api.vicanso.dev/rpc status=201\n",
    );
    let attr = parse_rules_attributed(
        &[],
        "break api.vicanso.dev/rpc body=abort\nmap-local api.vicanso.dev/rpc status=201",
    );

    // Non-matching conditional break must NOT consume terminal slot or record a "break" hit.
    let ctx_ok = ReqMatchCtx {
        host: "api.vicanso.dev",
        path: "/rpc",
        headers: &[],
        body: Some(br#"{"action":"proceed"}"#),
        ops: &[],
    };
    let eff = effect_with_req(&rules, &ctx_ok);
    assert_eq!(
        eff.action,
        Some(Action::MapLocal {
            path_prefix: "/rpc".into(),
            file: None,
            status: 201,
            fallback: false,
        })
    );
    let (summary, hits) = hit_details_with_req(&attr, &ctx_ok, true);
    assert_eq!(summary, "map-local");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].verb, "map-local");
    assert_eq!(hits[0].line_no, 2);

    // `body: None` (e.g. > 1 MB overflow) must NOT match `body=` rules, while unconditional rules still match.
    let ctx_overflow = ReqMatchCtx {
        host: "api.vicanso.dev",
        path: "/rpc",
        headers: &[],
        body: None,
        ops: &[],
    };
    let eff_overflow = effect_with_req(&rules, &ctx_overflow);
    assert_eq!(
        eff_overflow.action,
        Some(Action::MapLocal {
            path_prefix: "/rpc".into(),
            file: None,
            status: 201,
            fallback: false,
        })
    );
}

#[test]
fn dry_run_rules_matches_request_body_and_headers() {
    let mut session = crate::session::Session::default();
    let open = |s: &mut crate::session::Session, hdrs: Vec<(String, String)>, body: &[u8]| {
        let id = s.open(crate::session::FlowDraft {
            protocol: crate::session::Protocol::Http11,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/rpc".into(),
            url: "https://api.vicanso.dev/rpc".into(),
            request_headers: hdrs,
        });
        s.append_body(id, crate::session::Direction::Request, body);
    };
    open(
        &mut session,
        vec![("X-Env".into(), "gray".into())],
        br#"{"method":"pay","amount":100}"#,
    );
    open(
        &mut session,
        vec![("X-Env".into(), "prod".into())],
        br#"{"method":"ping"}"#,
    );
    open(
        &mut session,
        vec![("X-Env".into(), "gray".into())],
        br#"{"method":"ping"}"#,
    );

    let by_body = dry_run_rules(
        r#"delay api.vicanso.dev/rpc res 500ms "body=\"method\":\"pay\"""#,
        session.iter(),
    );
    assert_eq!(by_body.rule_count, 1);
    assert_eq!(by_body.total_flows, 3);
    assert_eq!(by_body.matched_flows, 1);

    let by_hdr = dry_run_rules(
        "header api.vicanso.dev/rpc res set X-Hit 1 header=X-Env:gray",
        session.iter(),
    );
    assert_eq!(by_hdr.matched_flows, 2);
}

#[test]
fn append_quick_rule_with_cond_roundtrips_all_request_kinds_and_rejects_non_cond() {
    let extra = QuickRuleExtra {
        op: "PayOp",
        req_body: r#""cmd":"pay""#,
        req_header: "X-Env:gray",
    };
    let cases: &[(QuickRule, bool, &str, &str)] = &[
        (QuickRule::Replace, true, "old", "new"),
        (QuickRule::Remote, false, "http://127.0.0.1:4000", ""),
        (QuickRule::Local, false, "", "429"),
        (QuickRule::Delay, false, "300ms", ""),
        (QuickRule::Delay, true, "800ms", ""),
        (QuickRule::Break, false, "X-Env:gray", r#""cmd":"pay""#),
        (QuickRule::BreakRes, false, "Content-Type:json", "error"),
        (QuickRule::Header, false, "X-Tag", "hello world"),
        (QuickRule::Query, false, "trace", "1"),
        (QuickRule::Json, true, "/ok", "false"),
        (QuickRule::NoCache, false, "", ""),
        (QuickRule::Block, false, "403", ""),
        (QuickRule::Hook, false, "http://127.0.0.1:9001/hook", "req"),
    ];
    let mut acc = String::new();
    for &(kind, mode, from, to) in cases {
        acc = append_quick_rule_with_cond(&acc, kind, "api.vicanso.dev/rpc", mode, from, to, extra)
            .unwrap_or_else(|| panic!("expected Some for {kind:?} mode={mode}"));
    }
    assert!(
        invalid_rule_lines(&acc).is_empty(),
        "invalid generated rules: {:?}\n{acc}",
        invalid_rule_lines(&acc)
    );
    let parsed = parse_rules(&acc);
    assert_eq!(parsed.len(), cases.len());
    for rule in &parsed {
        let cond = rule.req_cond().expect("expected ReqCond");
        assert_eq!(cond.op.as_deref(), Some("PayOp"));
        assert_eq!(cond.body.as_deref(), Some(r#""cmd":"pay""#));
        assert_eq!(cond.header, Some(("X-Env".into(), "gray".into())));
    }
    assert!(matches!(
        &parsed[3],
        Rule::Delay {
            response: false,
            ..
        }
    ));
    assert!(matches!(&parsed[4], Rule::Delay { response: true, .. }));

    for non_cond in [
        QuickRule::Cors,
        QuickRule::Throttle,
        QuickRule::Cert,
        QuickRule::Resolve,
    ] {
        let (from, to) = match non_cond {
            QuickRule::Throttle => ("3g", ""),
            QuickRule::Cert => ("/tmp/a.pem", ""),
            QuickRule::Resolve => ("127.0.0.1", ""),
            _ => ("", ""),
        };
        assert!(
            append_quick_rule_with_cond(
                "",
                non_cond,
                "api.vicanso.dev",
                false,
                from,
                to,
                QuickRuleExtra {
                    req_body: "x",
                    ..QuickRuleExtra::default()
                },
            )
            .is_none(),
            "{non_cond:?} must reject req_body"
        );
    }
}
