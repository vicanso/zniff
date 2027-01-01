use super::*;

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
        (QuickRule::Upstream, false, "socks5h://127.0.0.1:1080", ""),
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

#[test]
fn dry_run_counts_upstream_rule_with_host_path_and_op() {
    use crate::rules::dry_run_rules;
    use crate::session::{FlowDraft, Protocol, Session};

    let mut session = Session::default();
    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/graphql".into(),
        url: "https://api.vicanso.dev/graphql".into(),
        request_headers: vec![("X-Env".into(), "gray".into())],
    });
    session.append_body(
        f1,
        crate::session::Direction::Request,
        br#"{"operationName":"PayOp"}"#,
    );
    let _f2 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "other.vicanso.dev".into(),
        path: "/health".into(),
        url: "https://other.vicanso.dev/health".into(),
        request_headers: vec![],
    });

    let summary = dry_run_rules(
        "upstream api.vicanso.dev/graphql socks5h://127.0.0.1:1080 op=PayOp header=X-Env:gray",
        session.iter(),
    );
    assert_eq!(summary.rule_count, 1);
    assert_eq!(summary.total_flows, 2);
    assert_eq!(summary.matched_flows, 1);
    assert_eq!(summary.sample_targets, vec!["api.vicanso.dev/graphql"]);
}
