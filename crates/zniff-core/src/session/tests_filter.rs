use std::time::{Duration, SystemTime};

use super::*;

fn draft(host: &str) -> FlowDraft {
    FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: host.into(),
        path: "/".into(),
        url: format!("http://{host}/"),
        request_headers: vec![("Host".into(), host.into())],
    }
}

#[test]
fn gap_skips_the_hidden_neighbor() {
    let mut session = Session::default();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut open = |host: &str, path: &str| {
        session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: host.into(),
            path: path.into(),
            url: format!("http://{host}{path}"),
            request_headers: vec![],
        })
    };
    let first = open("alpha.test", "/item");
    let hidden = open("beta.test", "/secret");
    let third = open("gamma.test", "/item");
    session.set_started(first, base);
    session.set_started(hidden, base + Duration::from_millis(45));
    session.set_started(third, base + Duration::from_millis(45 + 1_240));
    let rows = session.matching_with_previous_start("item");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, first);
    assert_eq!(rows[0].1, None);
    assert_eq!(rows[1].0, third);
    assert_eq!(rows[1].1, Some(base));
}

#[test]
fn host_filter_is_a_substring() {
    let mut session = Session::default();
    let a = session.open(draft("api.example.com"));
    let _ = session.open(draft("other.test"));
    assert_eq!(session.ids_matching("EXAMPLE"), vec![a]);
    assert_eq!(session.ids_matching("").len(), 2);
}

#[test]
fn filter_matches_method_status_path_and_type() {
    let mut session = Session::default();
    let mut get = draft("api.example.com");
    get.path = "/v1/users?q=1".into();
    let get_id = session.open(get);
    session.set_response(
        get_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    let mut post = draft("other.test");
    post.method = "POST".into();
    post.path = "/v1/login".into();
    let post_id = session.open(post);
    session.set_response(post_id, 500, Vec::new(), None);
    let failed = session.open(draft("pin.test"));
    session.set_error(failed, "证书被拒绝");

    assert_eq!(session.ids_matching("GET"), vec![get_id, failed]);
    assert_eq!(session.ids_matching("POST /login"), vec![post_id]);
    assert_eq!(session.ids_matching("5xx"), vec![post_id]);
    assert_eq!(session.ids_matching("type:json"), vec![get_id]);
    assert_eq!(session.ids_matching("失败"), vec![failed]);
    assert_eq!(session.ids_matching("/v1"), vec![get_id, post_id]);
    assert_eq!(
        session
            .flows_matching("POST")
            .iter()
            .map(|flow| flow.id)
            .collect::<Vec<_>>(),
        vec![post_id]
    );
    assert_eq!(session.flows_matching("").len(), 3);
}

#[test]
fn filter_matches_body_and_header_keywords() {
    let mut session = Session::default();
    let mut first = draft("api.example.com");
    first
        .request_headers
        .push(("X-Trace".into(), "alpha-1".into()));
    let id = session.open(first);
    session.append_body(id, Direction::Request, b"{\"code\":1001}");
    session.set_response(
        id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    session.append_body(id, Direction::Response, b"{\"msg\":\"nope\"}");
    let other = session.open(draft("other.test"));
    session.append_body(other, Direction::Response, b"hello");

    assert_eq!(session.ids_matching("body:1001"), vec![id]);
    assert_eq!(session.ids_matching("BODY:Nope"), vec![id]);
    assert_eq!(session.ids_matching("header:x-trace"), vec![id]);
    assert_eq!(session.ids_matching("header:alpha"), vec![id]);
    assert_eq!(session.ids_matching("header:json"), vec![id]);
    assert!(session.ids_matching("body:1001 header:missing").is_empty());
    assert_eq!(session.ids_matching("body:hello"), vec![other]);
    assert_eq!(session.ids_matching("body:1001 example"), vec![id]);
}

#[test]
fn mute_and_pin_filter_and_pinned_flows_skip_eviction() {
    let mut session = Session::default();
    let noisy = session.open(draft("ads.example"));
    let kept = session.open(draft("api.example"));
    assert!(session.set_pinned(kept, true));
    assert_eq!(session.ids_matching("-ads.example"), vec![kept]);
    assert_eq!(session.ids_matching("mute:ads.example"), vec![kept]);
    assert_eq!(session.ids_matching("pin:"), vec![kept]);
    session.append_body(noisy, Direction::Response, &vec![1u8; BODY_CAP]);
    session.append_body(kept, Direction::Response, &vec![2u8; BODY_CAP]);
    let mut opened = 2u64;
    while session.get(noisy).is_some() && opened < 400 {
        let id = session.open(draft("new.test"));
        session.append_body(id, Direction::Response, &vec![3u8; BODY_CAP]);
        opened += 1;
    }
    assert!(session.get(noisy).is_none());
    assert!(session.get(kept).is_some());
    assert!(session.get(kept).unwrap().pinned);
}

#[test]
fn slow_filter_matches_the_one_second_warning() {
    let mut session = Session::default();
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let slow = session.open(draft("slow.test"));
    session.set_started(slow, now - Duration::from_secs(2));
    session.restore_imported(slow, None, Some(now), None, None);
    let fast = session.open(draft("fast.test"));
    session.set_started(fast, now - Duration::from_millis(200));
    session.restore_imported(fast, None, Some(now), None, None);
    let _ = fast;
    let edge = session.open(draft("edge.test"));
    session.set_started(edge, now);
    session.restore_imported(edge, None, Some(now + SLOW_AFTER), None, None);
    let young = session.open(draft("young.test"));
    session.set_started(young, crate::clock::now());
    let _ = young;
    let pending = session.open(draft("pending.test"));
    session.set_started(pending, crate::clock::now() - Duration::from_secs(2));

    assert_eq!(session.ids_matching("slow:"), vec![slow, edge, pending]);
    assert_eq!(session.ids_matching("SLOW: slow.test"), vec![slow]);
    assert!(session.ids_matching("slow: fast.test").is_empty());
    assert!(!is_slow(now, None, now + Duration::from_millis(200),));
    assert!(!is_slow(
        now,
        Some(now + Duration::from_millis(999)),
        now + Duration::from_secs(5),
    ));
}

#[test]
fn filter_supports_domain_or_and_path_prefix_or() {
    let mut session = Session::default();
    let mut a = draft("api.example.com");
    a.path = "/v1/users/list".into();
    let id_a = session.open(a);
    session.set_response(id_a, 200, Vec::new(), None);

    let mut b = draft("cdn.other.org");
    b.method = "POST".into();
    b.path = "/auth/token".into();
    let id_b = session.open(b);
    session.set_response(id_b, 401, Vec::new(), None);

    let mut c = draft("sub.third.net");
    c.method = "DELETE".into();
    c.path = "/legacy/v1/users".into();
    let id_c = session.open(c);
    session.set_response(id_c, 502, Vec::new(), None);

    assert_eq!(
        session.ids_matching("host:*.example.com|*.other.org"),
        vec![id_a, id_b]
    );
    assert_eq!(
        session.ids_matching("host:*.example.com | *.third.net"),
        vec![id_a, id_c]
    );
    assert!(session.ids_matching("host:example.com").is_empty());
    assert_eq!(session.ids_matching("path:/v1|/auth"), vec![id_a, id_b]);
    assert_eq!(session.ids_matching("path:/v1 | /auth"), vec![id_a, id_b]);
    assert_eq!(session.ids_matching("GET|POST"), vec![id_a, id_b]);
    assert_eq!(session.ids_matching("2xx|5xx"), vec![id_a, id_c]);
    assert_eq!(session.ids_matching("mute:other.org|third.net"), vec![id_a]);
}

#[test]
fn host_filter_uses_exact_and_wildcard_matching() {
    let mut session = Session::default();
    let id_root = session.open(draft("baidu.com"));
    let id_sub = session.open(draft("api.baidu.com"));
    let id_deep = session.open(draft("v2.api.baidu.com"));
    let id_fake = session.open(draft("fakebaidu.com"));

    assert_eq!(session.ids_matching("host:baidu.com"), vec![id_root]);
    assert_eq!(
        session.ids_matching("host:*.baidu.com"),
        vec![id_sub, id_deep]
    );
    assert_eq!(
        session.ids_matching("host:*baidu*"),
        vec![id_root, id_sub, id_deep, id_fake]
    );
    assert_eq!(session.ids_matching("host:api.*.com"), vec![id_sub]);
    assert_eq!(
        session.ids_matching("baidu"),
        vec![id_root, id_sub, id_deep, id_fake]
    );
    assert_eq!(
        session.ids_matching("-host:baidu.com"),
        vec![id_sub, id_deep, id_fake]
    );
}

#[test]
fn comment_app_filter_and_clear_unpinned_work() {
    let mut session = Session::default();
    let a = session.open(draft("api.test"));
    let b = session.open(draft("cdn.test"));
    session.set_client_ip(a, "127.0.0.1 (curl)");
    session.set_client_ip(b, "127.0.0.1 (Safari)");
    session.set_comment(a, "login regression ticket-42");
    session.set_pinned(a, true);

    assert_eq!(session.ids_matching("app:curl"), vec![a]);
    assert_eq!(session.ids_matching("proc:safari"), vec![b]);
    assert_eq!(session.ids_matching("note:"), vec![a]);
    assert_eq!(session.ids_matching("note:ticket-42"), vec![a]);
    assert_eq!(session.ids_matching("comment:regression"), vec![a]);
    assert_eq!(session.ids_matching("ticket-42"), vec![a]);

    assert_eq!(session.clear_unpinned(), 1);
    assert_eq!(session.len(), 1);
    assert_eq!(session.ids_matching(""), vec![a]);
}

#[test]
fn filter_matches_color_tags_bilingual_any_or_and_negation() {
    let mut session = Session::default();
    let f_red = session.open(draft("api.vicanso.dev"));
    let f_blue = session.open(draft("cdn.vicanso.dev"));
    let f_purple = session.open(draft("auth.vicanso.dev"));
    let f_plain = session.open(draft("plain.vicanso.dev"));
    assert!(session.set_flow_color(f_red, Some(FlowColor::Red)));
    assert!(session.set_color(f_blue, Some("蓝色".into())));
    assert!(session.set_flow_color(f_purple, Some(FlowColor::Purple)));

    assert_eq!(session.ids_matching("color:red"), vec![f_red]);
    assert_eq!(session.ids_matching("color:红"), vec![f_red]);
    assert_eq!(session.ids_matching("color:红色"), vec![f_red]);
    assert_eq!(session.ids_matching("color:blue"), vec![f_blue]);
    assert_eq!(session.ids_matching("color:蓝"), vec![f_blue]);
    assert_eq!(
        session.ids_matching("color:red|purple"),
        vec![f_red, f_purple]
    );
    assert_eq!(session.ids_matching("color:红,紫"), vec![f_red, f_purple]);
    assert_eq!(
        session.ids_matching("color:any"),
        vec![f_red, f_blue, f_purple]
    );
    assert_eq!(
        session.ids_matching("color:*"),
        vec![f_red, f_blue, f_purple]
    );
    assert_eq!(
        session.ids_matching("-color:red"),
        vec![f_blue, f_purple, f_plain]
    );
    assert_eq!(
        session.ids_matching("-color:蓝"),
        vec![f_red, f_purple, f_plain]
    );
    assert_eq!(session.ids_matching("-color:any"), vec![f_plain]);
    assert_eq!(session.ids_matching("-color:*"), vec![f_plain]);
    assert!(session.ids_matching("color:bogus").is_empty());
}

#[test]
fn filter_matches_ws_messages_and_repeat_tags() {
    let mut session = Session::default();
    let f1 = session.open(draft("ws.test"));
    session.add_message(f1, Direction::Response, "文本", "order_created:9981");
    let f2 = session.open(draft("api.test"));
    session.set_comment(f2, "repeat:1 (1/3)");
    let f3 = session.open(draft("api.test"));
    session.set_comment(f3, "repeat:10 (1/2)");

    assert_eq!(session.ids_matching("body:order_created"), vec![f1]);
    assert_eq!(session.ids_matching("repeat:"), vec![f2, f3]);
    assert_eq!(session.ids_matching("repeat:1"), vec![f1, f2]);
    assert_eq!(session.ids_matching("repeat:#10"), vec![f3]);
}

#[test]
fn filter_matches_graphql_operations() {
    let mut session = Session::default();
    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.test".into(),
        path: "/graphql".into(),
        url: "https://api.test/graphql".into(),
        request_headers: Vec::new(),
    });
    session.append_body(
        f1,
        Direction::Request,
        br#"{"operationName":"GetCart","query":"query GetCart { cart { id } }"}"#,
    );
    let f2 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.test".into(),
        path: "/graphql".into(),
        url: "https://api.test/graphql".into(),
        request_headers: Vec::new(),
    });
    session.append_body(
        f2,
        Direction::Request,
        br#"{"query":"mutation CheckoutOrder { checkout { id } }"}"#,
    );
    let f3 = session.open(draft("api.test"));

    assert_eq!(session.ids_matching("op:"), vec![f1, f2]);
    assert_eq!(session.ids_matching("op:GetCart"), vec![f1]);
    assert_eq!(session.ids_matching("gql:Checkout*"), vec![f2]);
    assert_eq!(
        session.ids_matching("op:GetCart|CheckoutOrder"),
        vec![f1, f2]
    );
    let _ = f3;
}

#[test]
fn combine_filters_applies_secondary_filter_strictly_within_base_results() {
    let mut session = Session::default();
    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "a.example.com".into(),
        path: "/api/orders".into(),
        url: "https://a.example.com/api/orders".into(),
        request_headers: Vec::new(),
    });
    let f2 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "b.example.com".into(),
        path: "/api/users".into(),
        url: "https://b.example.com/api/users".into(),
        request_headers: Vec::new(),
    });
    let f3 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "c.example.com".into(),
        path: "/api/orders".into(),
        url: "https://c.example.com/api/orders".into(),
        request_headers: Vec::new(),
    });

    let base = "host:a.example.com|b.example.com path:/api";
    assert_eq!(session.ids_matching(base), vec![f1, f2]);

    // Secondary host filter narrows to `a.example.com`, does NOT union with `b.example.com`.
    let combined_a = combine_filters(base, "host:a.example.com");
    assert_eq!(session.ids_matching(&combined_a), vec![f1]);

    // Secondary host filter for `c.example.com` (excluded by base) returns empty.
    let combined_c = combine_filters(base, "host:c.example.com");
    assert!(session.ids_matching(&combined_c).is_empty());

    // Secondary path prefix filter narrows within base `path:/api`.
    let combined_orders = combine_filters(base, "path:/api/orders");
    assert_eq!(session.ids_matching(&combined_orders), vec![f1]);
    let _ = f3;
}

#[test]
fn composite_filters_and_negations_work_as_expected() {
    let mut session = Session::default();
    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "graphql.example.com".into(),
        path: "/graphql".into(),
        url: "https://graphql.example.com/graphql".into(),
        request_headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Client-ID".into(), "MobileApp-v2".into()),
        ],
    });
    session.append_body(
        f1,
        Direction::Request,
        br#"{"operationName":"FetchUserProfile","query":"query FetchUserProfile { me { id name } }"}"#,
    );
    session.set_response(
        f1,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    session.append_body(
        f1,
        Direction::Response,
        br#"{"data":{"me":{"id":"42","name":"Alice"}}}"#,
    );
    session.mark_finished(f1);

    let f2 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "cdn.example.com".into(),
        path: "/assets/style.css".into(),
        url: "https://cdn.example.com/assets/style.css".into(),
        request_headers: vec![("X-Client-ID".into(), "WebApp".into())],
    });
    session.set_response(f2, 404, vec![], None);
    session.mark_finished(f2);

    // GraphQL op filter
    assert_eq!(session.ids_matching("op:FetchUserProfile"), vec![f1]);
    assert_eq!(session.ids_matching("gql:FetchUserProfile"), vec![f1]);
    assert!(session.ids_matching("op:NonExistent").is_empty());

    // Header filter (case-insensitive name and value)
    assert_eq!(session.ids_matching("header:x-client-id"), vec![f1, f2]);
    assert_eq!(session.ids_matching("header:mobileapp"), vec![f1]);

    // Negative term exclusion (-word or mute:word)
    assert_eq!(
        session.ids_matching("host:*.example.com -graphql"),
        vec![f2]
    );
    assert_eq!(
        session.ids_matching("host:*.example.com mute:cdn"),
        vec![f1]
    );

    // Method and status combinations
    assert_eq!(session.ids_matching("POST 200"), vec![f1]);
    assert_eq!(session.ids_matching("GET 4xx"), vec![f2]);
}

fn seed_negative_filter_session() -> (Session, [u64; 4]) {
    let mut session = Session::default();
    let now = crate::clock::now();

    let f1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.alpha.com".into(),
        path: "/graphql".into(),
        url: "https://api.alpha.com/graphql".into(),
        request_headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Trace".into(), "trace-alpha".into()),
        ],
    });
    session.set_client_ip(f1, "127.0.0.1 (Google Chrome)");
    session.append_body(
        f1,
        Direction::Request,
        br#"{"operationName":"IntrospectionQuery","query":"query IntrospectionQuery { __schema { queryType { name } } }"}"#,
    );
    session.set_response(
        f1,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        None,
    );
    session.append_body(f1, Direction::Response, b"schema_payload_ok");
    session.set_pinned(f1, true);
    session.set_comment(f1, "noisy introspection");
    session.mark_finished_at(f1, now + Duration::from_millis(80));

    let f2 = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "OPTIONS".into(),
        host: "sub.beta.org".into(),
        path: "/healthz/ping".into(),
        url: "https://sub.beta.org/healthz/ping".into(),
        request_headers: vec![("Origin".into(), "https://app.test".into())],
    });
    session.set_client_ip(f2, "10.0.0.8 (curl)");
    session.set_response(
        f2,
        204,
        vec![("Content-Type".into(), "text/plain".into())],
        None,
    );
    session.set_comment(f2, "repeat:1 (1/2)");
    session.mark_finished_at(f2, now + Duration::from_millis(1500));

    let f3 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "cdn.gamma.net".into(),
        path: "/static/logo.png".into(),
        url: "https://cdn.gamma.net/static/logo.png".into(),
        request_headers: vec![("Accept".into(), "image/png".into())],
    });
    session.set_client_ip(f3, "127.0.0.1 (Safari)");
    session.set_response(
        f3,
        304,
        vec![
            ("Content-Type".into(), "image/png".into()),
            ("Cache-Control".into(), "max-age=3600".into()),
        ],
        None,
    );
    session.mark_finished_at(f3, now + Duration::from_millis(40));

    let f4 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "api.delta.io".into(),
        path: "/graphql".into(),
        url: "https://api.delta.io/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    session.set_client_ip(f4, "192.168.1.9 (MyApp)");
    session.append_body(
        f4,
        Direction::Request,
        br#"{"operationName":"CheckoutOrder","query":"mutation CheckoutOrder { checkout { id } }"}"#,
    );
    session.set_error(f4, "断点丢弃");
    session.add_message(f4, Direction::Response, "文本", "heartbeat_ping");

    (session, [f1, f2, f3, f4])
}

#[test]
fn negative_keyed_filter_tokens_and_or_groups_work() {
    let (session, [f1, f2, f3, f4]) = seed_negative_filter_session();

    // -host: / -domain: with wildcard and `|` / `, ` OR
    assert_eq!(
        session.ids_matching("-host:api.alpha.com|*.beta.org"),
        vec![f3, f4]
    );
    assert_eq!(
        session.ids_matching("-domain:cdn.gamma.net, *.beta.org"),
        vec![f1, f4]
    );

    // -path:
    assert_eq!(session.ids_matching("-path:/healthz|/static"), vec![f1, f4]);

    // -app: / -proc: / -ip: / -client:
    assert_eq!(
        session.ids_matching("-app:Google_Chrome|curl"),
        vec![f3, f4]
    );
    assert_eq!(
        session.ids_matching("-proc:safari -ip:10.0.0"),
        vec![f1, f4]
    );
    assert_eq!(session.ids_matching("-client:myapp"), vec![f1, f2, f3]);

    // -status: exact, class, err / fail / 失败
    assert_eq!(session.ids_matching("-status:204|3xx|err"), vec![f1]);
    assert_eq!(session.ids_matching("-status:fail,200"), vec![f2, f3]);
    assert_eq!(session.ids_matching("-status:失败"), vec![f1, f2, f3]);

    // -method:
    assert_eq!(session.ids_matching("-method:OPTIONS|GET"), vec![f1, f4]);

    // -type: / -ct:
    assert_eq!(session.ids_matching("-type:image|plain"), vec![f1, f4]);
    assert_eq!(session.ids_matching("-ct:json"), vec![f2, f3]);

    // -op: / -gql: / -operation:
    assert_eq!(
        session.ids_matching("-op:IntrospectionQuery"),
        vec![f2, f3, f4]
    );
    assert_eq!(session.ids_matching("op: -gql:Introspection*"), vec![f4]);
    assert_eq!(session.ids_matching("-operation:"), vec![f2, f3]);

    // -note: / -comment: and -repeat:
    assert_eq!(session.ids_matching("-note:"), vec![f3, f4]);
    assert_eq!(
        session.ids_matching("-comment:introspection|repeat"),
        vec![f3, f4]
    );
    assert_eq!(session.ids_matching("-repeat:"), vec![f1, f3, f4]);
    assert_eq!(session.ids_matching("-repeat:1"), vec![f3, f4]);

    // -pin: and -slow:
    assert_eq!(session.ids_matching("-pin:"), vec![f2, f3, f4]);
    assert_eq!(session.ids_matching("-slow:"), vec![f1, f3, f4]);

    // -header: and -body:
    assert_eq!(
        session.ids_matching("-header:x-trace|cache-control"),
        vec![f2, f4]
    );
    assert_eq!(
        session.ids_matching("-body:schema_payload|heartbeat_ping"),
        vec![f2, f3]
    );

    // Bare `-keyword` and `mute:` continue working identically alongside negative tokens.
    assert_eq!(
        session.ids_matching("-gamma mute:beta -status:err"),
        vec![f1]
    );
}

#[test]
fn plan_filter_handles_spilled_negative_body_and_op_predicates() {
    let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));

    let make_gql_body = |op: &str, filler: u8| -> Vec<u8> {
        let pad = String::from_utf8(vec![filler; 1200]).unwrap();
        format!(
            r#"{{"operationName":"{op}","query":"query {op} {{ viewer {{ id }} }}","variables":{{"pad":"{pad}"}}}}"#
        )
        .into_bytes()
    };

    let g1 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "gql.test".into(),
        path: "/graphql".into(),
        url: "https://gql.test/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    session.append_body(
        g1,
        Direction::Request,
        &make_gql_body("IntrospectionQuery", b'x'),
    );
    let mut res1 = vec![b'a'; 1200];
    res1.extend_from_slice(b"-secret-token-alpha");
    session.append_body(g1, Direction::Response, &res1);
    session.mark_finished(g1);

    let g2 = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "gql.test".into(),
        path: "/graphql".into(),
        url: "https://gql.test/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    session.append_body(g2, Direction::Request, &make_gql_body("GetOrders", b'y'));
    let mut res2 = vec![b'b'; 1200];
    res2.extend_from_slice(b"-order-list-ok");
    session.append_body(g2, Direction::Response, &res2);
    session.mark_finished(g2);

    // Confirm both request and response bodies spilled to disk.
    assert!(session.get(g1).unwrap().request_spill.is_some());
    assert!(session.get(g1).unwrap().response_spill.is_some());
    assert!(session.get(g2).unwrap().request_spill.is_some());
    assert!(session.get(g2).unwrap().response_spill.is_some());

    let ids_no_introspection: Vec<u64> = session
        .plan_filter("-op:IntrospectionQuery")
        .finish()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids_no_introspection, vec![g2]);
    assert_eq!(
        session.filtered_stats("-op:IntrospectionQuery").total_count,
        1
    );

    let ids_no_secret: Vec<u64> = session
        .plan_filter("-body:secret-token-alpha")
        .finish()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids_no_secret, vec![g2]);
    assert_eq!(
        session
            .filtered_stats("-body:secret-token-alpha")
            .total_count,
        1
    );
}

#[test]
fn filter_rule_token_matches_lines_groups_verbs_and_negation() {
    let mut s = Session::default();
    let make_draft = |path: &str| FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.test".into(),
        path: path.into(),
        url: format!("https://api.test{path}"),
        request_headers: vec![],
    };
    let f1 = s.open(make_draft("/one"));
    let f2 = s.open(make_draft("/two"));
    let f3 = s.open(make_draft("/three"));
    let f4 = s.open(make_draft("/legacy"));

    s.set_rule_hit_details(
        f1,
        "replace header",
        vec![
            RuleHit {
                group_name: None,
                line_no: 2,
                verb: "replace".into(),
            },
            RuleHit {
                group_name: None,
                line_no: 5,
                verb: "header".into(),
            },
        ],
    );
    s.set_rule_hit_details(
        f2,
        "map-local",
        vec![RuleHit {
            group_name: Some("Mock".into()),
            line_no: 2,
            verb: "map-local".into(),
        }],
    );
    s.set_rule_hit(f4, "delay");

    assert_eq!(s.ids_matching("rule:"), vec![f1, f2, f4]);
    assert_eq!(s.ids_matching("-rule:"), vec![f3]);
    assert_eq!(s.ids_matching("rule:2"), vec![f1, f2]);
    assert_eq!(s.ids_matching("rule:#5"), vec![f1]);
    assert_eq!(s.ids_matching("rule:mock:2"), vec![f2]);
    assert_eq!(s.ids_matching("rule:replace"), vec![f1]);
    assert_eq!(s.ids_matching("rule:replace|delay"), vec![f1, f4]);
    assert_eq!(s.ids_matching("rule:mock"), vec![f2]);
    assert_eq!(s.ids_matching("-rule:replace"), vec![f2, f3, f4]);
    assert_eq!(s.ids_matching("-rule:mock:2"), vec![f1, f3, f4]);

    s.set_rule_hit_details(
        f3,
        "cors",
        vec![RuleHit {
            group_name: Some("Charles XML".into()),
            line_no: 4,
            verb: "cors".into(),
        }],
    );
    assert_eq!(s.ids_matching(r#"rule:"Charles XML":4"#), vec![f3]);
    assert_eq!(s.ids_matching(r#"rule:"Charles XML""#), vec![f3]);
    assert_eq!(s.ids_matching(r#"-rule:"Charles XML":4"#), vec![f1, f2, f4]);
}

#[test]
fn header_filter_supports_keyword_key_value_and_negation() {
    let mut session = Session::default();

    let mut d_a = draft("api.vicanso.dev");
    d_a.request_headers = vec![
        ("X-Real-Ip".into(), "10.1.225.22".into()),
        ("Origin".into(), "https://api.vicanso.dev".into()),
        ("Cookie".into(), "a=b; c=d".into()),
        ("Authorization".into(), "Bearer tok 1".into()),
    ];
    let a = session.open(d_a);
    session.set_response(
        a,
        200,
        vec![("X-Resp-Time".into(), "12:34:56".into())],
        None,
    );

    let mut d_b = draft("api.vicanso.dev");
    d_b.request_headers = vec![
        ("X-Real-Ip".into(), "10.0.0.1".into()),
        ("X-Forwarded-For".into(), "10.1.225.22".into()),
    ];
    let b = session.open(d_b);

    let mut d_c = draft("api.vicanso.dev");
    d_c.request_headers = vec![
        ("X-My-X-Real-Ip".into(), "10.1.225.22".into()),
        ("X-Real-Ip".into(), "::1".into()),
    ];
    let c = session.open(d_c);

    let mut d_d = draft("api.vicanso.dev");
    d_d.request_headers = vec![("Content-Type".into(), "application/json".into())];
    let d = session.open(d_d);

    // 1. Keyword matches any header name or value.
    assert_eq!(session.ids_matching("header:x-real-ip"), vec![a, b, c]);
    assert_eq!(session.ids_matching("header:10.1.225.22"), vec![a, b, c]);

    // 2 & 3. `=` and `:` bind exact header name + value substring on the same header.
    assert_eq!(
        session.ids_matching("header:x-real-ip=10.1.225.22"),
        vec![a]
    );
    assert_eq!(
        session.ids_matching("header:X-Real-Ip=10.1.225.22"),
        vec![a]
    );
    assert_eq!(
        session.ids_matching("header:x-real-ip:10.1.225.22"),
        vec![a]
    );

    // 4. Negation works for paired matches and presence checks.
    assert_eq!(
        session.ids_matching("-header:x-real-ip=10.1.225.22"),
        vec![b, c, d]
    );
    assert_eq!(
        session.ids_matching("-header:x-real-ip:10.1.225.22"),
        vec![b, c, d]
    );
    assert_eq!(session.ids_matching("header:x-real-ip="), vec![a, b, c]);
    assert_eq!(session.ids_matching("-header:x-real-ip="), vec![d]);

    // Colons/equals inside values, URLs, timestamps, quotes, response headers, and OR groups.
    assert_eq!(session.ids_matching("header:x-real-ip=::1"), vec![c]);
    assert_eq!(session.ids_matching("header:cookie=a=b"), vec![a]);
    assert_eq!(
        session.ids_matching("header:origin=https://api.vicanso.dev"),
        vec![a]
    );
    assert_eq!(
        session.ids_matching("header:https://api.vicanso.dev"),
        vec![a]
    );
    assert_eq!(session.ids_matching("header:12:34:56"), vec![a]);
    assert_eq!(session.ids_matching("header:x-resp-time=12:34:56"), vec![a]);
    assert_eq!(
        session.ids_matching("header:authorization=\"bearer tok 1\""),
        vec![a]
    );
    assert_eq!(
        session.ids_matching("header:x-real-ip=10.1.225.22|x-real-ip=10.0.0.1"),
        vec![a, b]
    );
}

#[test]
fn plan_filter_after_handles_unsorted_ids_and_preserves_marker_context() {
    let mut session = Session::default();
    let now = crate::clock::now();
    let mk_flow = |id: u64, protocol: Protocol, method: &str, host: &str, path: &str| Flow {
        id,
        protocol,
        method: method.to_string(),
        host: host.to_string(),
        path: path.to_string(),
        url: if host.is_empty() {
            String::new()
        } else {
            format!("https://{host}{path}")
        },
        client_ip: String::new(),
        conn_info: LazyConnInfo::default(),
        status: (protocol != Protocol::Marker).then_some(200),
        error: None,
        request_headers: Vec::new(),
        response_headers: Vec::new(),
        request_body: Vec::new(),
        response_body: Vec::new(),
        request_spill: None,
        response_spill: None,
        request_truncated: false,
        response_truncated: false,
        started: now,
        response_at: None,
        finished_at: Some(now),
        request_bytes: 0,
        response_bytes: 0,
        messages: Vec::new(),
        messages_truncated: false,
        pinned: false,
        rule_hit: String::new(),
        rule_hits: Vec::new(),
        comment: String::new(),
        rev: id,
        cold: None,
        accounted: 0,
    };

    // Push non-monotonic IDs [10, 4 (marker), 20, 5] so `ids_unsorted == true`.
    session.push_flow(mk_flow(
        10,
        Protocol::Http2,
        "GET",
        "api.vicanso.dev",
        "/ten",
    ));
    session.push_flow(mk_flow(4, Protocol::Marker, "MARK", "", "phase-a"));
    session.push_flow(mk_flow(
        20,
        Protocol::Http2,
        "GET",
        "api.vicanso.dev",
        "/twenty",
    ));
    session.push_flow(mk_flow(
        5,
        Protocol::Http2,
        "GET",
        "api.vicanso.dev",
        "/five",
    ));
    assert!(session.ids_unsorted);

    let (plan_empty, cursor_empty) = session.plan_filter_after("", 5);
    let ids_empty: Vec<u64> = plan_empty.finish().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids_empty, vec![10, 20]);
    assert_eq!(cursor_empty, 5);

    let (plan_marked, cursor_marked) = session.plan_filter_after("mark:phase-a", 5);
    let ids_marked: Vec<u64> = plan_marked.finish().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids_marked, vec![20]);
    assert_eq!(cursor_marked, 5);

    let (plan_deferred, _) = session.plan_filter_after("host:api.vicanso.dev body:", 5);
    let ids_deferred: Vec<u64> = plan_deferred
        .finish()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids_deferred, vec![10, 20]);
}

#[test]
fn filter_matches_grpc_status_aliases_negation_and_trailers() {
    let mut session = Session::default();
    let ok_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "grpc.vicanso.dev".into(),
        path: "/vicanso.Greeter/Hello".into(),
        url: "https://grpc.vicanso.dev/vicanso.Greeter/Hello".into(),
        request_headers: vec![("content-type".into(), "application/grpc".into())],
    });
    session.replace_response(
        ok_id,
        200,
        vec![("content-type".into(), "application/grpc+proto".into())],
        Vec::new(),
    );
    session.set_response_trailers(ok_id, vec![("grpc-status".into(), "0".into())]);

    let err_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "POST".into(),
        host: "grpc.vicanso.dev".into(),
        path: "/vicanso.Greeter/Fail".into(),
        url: "https://grpc.vicanso.dev/vicanso.Greeter/Fail".into(),
        request_headers: vec![("content-type".into(), "application/grpc".into())],
    });
    session.replace_response(
        err_id,
        200,
        vec![
            ("content-type".into(), "application/grpc".into()),
            ("grpc-status".into(), "7".into()),
        ],
        Vec::new(),
    );

    let http_id = session.open(FlowDraft {
        protocol: Protocol::Http2,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/health".into(),
        url: "https://api.vicanso.dev/v1/health".into(),
        request_headers: vec![],
    });
    session.replace_response(http_id, 200, vec![], Vec::new());

    assert_eq!(session.ids_matching("grpc:"), vec![ok_id, err_id]);
    assert_eq!(session.ids_matching("-grpc:"), vec![http_id]);
    assert_eq!(session.ids_matching("grpc:0"), vec![ok_id]);
    assert_eq!(session.ids_matching("grpc:ok"), vec![ok_id]);
    assert_eq!(session.ids_matching("grpc:err"), vec![err_id]);
    assert_eq!(session.ids_matching("grpc:7"), vec![err_id]);
    assert_eq!(session.ids_matching("grpc:permission_denied"), vec![err_id]);
    assert_eq!(session.ids_matching("grpc:5|7"), vec![err_id]);
    assert_eq!(session.ids_matching("grpc: -grpc:0"), vec![err_id]);
}

#[test]
fn graphql_kind_filtering_supports_query_mutation_subscription_without_breaking_op_names() {
    let mut session = Session::default();
    let make_gql = |session: &mut Session, body: &[u8]| -> u64 {
        let id = session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "POST".into(),
            host: "gql.vicanso.dev".into(),
            path: "/graphql".into(),
            url: "https://gql.vicanso.dev/graphql".into(),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        session.append_body(id, Direction::Request, body);
        id
    };
    let q_anon = make_gql(&mut session, br#"{"query":"{ viewer { id } }"}"#);
    let q_named = make_gql(
        &mut session,
        br#"{"operationName":"GetUser","query":"query GetUser { user { id } }"}"#,
    );
    let mut_id = make_gql(
        &mut session,
        br#"{"operationName":"CreateOrder","query":"mutation CreateOrder { createOrder { id } }"}"#,
    );
    let sub_id = make_gql(
        &mut session,
        br#"{"operationName":"WatchEvents","query":"subscription WatchEvents { events { id } }"}"#,
    );
    let rest_id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/ping".into(),
        url: "https://api.vicanso.dev/v1/ping".into(),
        request_headers: Vec::new(),
    });

    assert_eq!(session.ids_matching("gql:query"), vec![q_anon, q_named]);
    assert_eq!(session.ids_matching("op:query"), vec![q_anon, q_named]);
    assert_eq!(session.ids_matching("gql:mutation"), vec![mut_id]);
    assert_eq!(session.ids_matching("operation:subscription"), vec![sub_id]);
    assert_eq!(
        session.ids_matching("gql:mutation|subscription"),
        vec![mut_id, sub_id]
    );
    assert_eq!(
        session.ids_matching("gql: -gql:query"),
        vec![mut_id, sub_id]
    );
    assert_eq!(session.ids_matching("gql:GetUser"), vec![q_named]);
    assert_eq!(session.ids_matching("op:Create*"), vec![mut_id]);
    assert_eq!(session.ids_matching("-gql:"), vec![rest_id]);
}
