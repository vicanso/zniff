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
