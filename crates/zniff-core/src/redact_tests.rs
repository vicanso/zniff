use super::*;
use crate::session::Direction;

#[test]
fn redact_flow_sanitizes_headers_query_json_form_and_flags_binary() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "api.example.test".into(),
        path: "/v1/login?access_token=tok123&page=2&custom_sec=abc".into(),
        url: "https://api.example.test/v1/login?access_token=tok123&page=2&custom_sec=abc".into(),
        request_headers: vec![
            ("Authorization".into(), "Bearer eyJhbGciOiJIUzI1NiJ9".into()),
            ("Cookie".into(), "sid=s1; theme=dark".into()),
            ("X-Custom-Header".into(), "my-secret-header".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
    });
    session.append_body(
        id,
        Direction::Request,
        br#"{"username":"alice","password":"p@ssw0rd","nested":{"custom_sec":"xyz","ok":1}}"#,
    );
    session.set_response(
        id,
        200,
        vec![
            (
                "Set-Cookie".into(),
                "session_id=abc999; Path=/; HttpOnly; Secure".into(),
            ),
            ("Content-Type".into(), "application/octet-stream".into()),
        ],
        None,
    );
    session.append_body(id, Direction::Response, &[0xff, 0x00, 0xfe, 0x01]);
    session.mark_finished(id);

    let original = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "custom_sec, X-Custom-Header");
    let (sanitized, report) = redact_flow(&original, &opts);

    // Original capture in session is untouched
    let untouched = session.hydrated(id).unwrap();
    assert!(untouched.url.contains("tok123"));

    // Query parameters
    assert_eq!(
        sanitized.url,
        "https://api.example.test/v1/login?access_token=[REDACTED]&page=2&custom_sec=[REDACTED]"
    );
    assert_eq!(
        sanitized.path,
        "/v1/login?access_token=[REDACTED]&page=2&custom_sec=[REDACTED]"
    );
    assert_eq!(report.redacted_query_params, 2);

    // Headers
    assert_eq!(sanitized.request_headers[0].1, "Bearer [REDACTED]");
    assert_eq!(
        sanitized.request_headers[1].1,
        "sid=[REDACTED]; theme=[REDACTED]"
    );
    assert_eq!(sanitized.request_headers[2].1, "[REDACTED]");
    assert_eq!(
        sanitized.response_headers[0].1,
        "session_id=[REDACTED]; Path=/; HttpOnly; Secure"
    );
    assert_eq!(report.redacted_headers, 4);

    // Request JSON body
    let body_json: serde_json::Value = serde_json::from_slice(&sanitized.request_body).unwrap();
    assert_eq!(body_json["username"], "alice");
    assert_eq!(body_json["password"], "[REDACTED]");
    assert_eq!(body_json["nested"]["custom_sec"], "[REDACTED]");
    assert_eq!(body_json["nested"]["ok"], 1);
    assert_eq!(report.redacted_body_fields, 2);

    // Binary response body flagged as unsanitizable
    assert!(!report.unsanitizable_req_body);
    assert!(report.unsanitizable_res_body);
    assert!(
        sanitized
            .comment
            .contains("[REDACTED; res body format not sanitizable]"),
        "comment={}",
        sanitized.comment
    );
}

#[test]
fn redact_json_cookie_casing_and_header_keys() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "cookie": "sid=123",
            "Cookie": "sid=456",
            "COOKIE": "sid=789",
            "set-cookie": "session=abc; Secure",
            "Set-Cookie": "session=def; HttpOnly",
            "set_cookie": "session=ghi",
            "setCookie": "session=jkl",
            "cookies": ["a", "b"],
            "accessToken": "secret_tok",
            "access-token": "secret_tok_2",
            "clientSecret": "client_sec",
            "x-api-key": "my_api_key",
            "csrfToken": "csrf_val",
            "username": "john_doe"
        }"#,
    )
    .unwrap();

    let count = redact_json_value(&mut val, &opts);
    assert_eq!(count, 13);
    assert_eq!(val["cookie"], "[REDACTED]");
    assert_eq!(val["Cookie"], "[REDACTED]");
    assert_eq!(val["COOKIE"], "[REDACTED]");
    assert_eq!(val["set-cookie"], "[REDACTED]");
    assert_eq!(val["Set-Cookie"], "[REDACTED]");
    assert_eq!(val["set_cookie"], "[REDACTED]");
    assert_eq!(val["setCookie"], "[REDACTED]");
    assert_eq!(val["cookies"], "[REDACTED]");
    assert_eq!(val["accessToken"], "[REDACTED]");
    assert_eq!(val["access-token"], "[REDACTED]");
    assert_eq!(val["clientSecret"], "[REDACTED]");
    assert_eq!(val["x-api-key"], "[REDACTED]");
    assert_eq!(val["csrfToken"], "[REDACTED]");
    assert_eq!(val["username"], "john_doe");
}

#[test]
fn redact_json_url_query_secrets_and_nested_urls() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "url": "https://api.example.com/oauth?token=xyz123&secret=abc456&client_id=my_app",
            "path": "/v1/auth?access_token=secret_tok&user=alice",
            "links": [
                "https://cdn.example.com/file?api_key=secretkey&download=1"
            ],
            "oauth_redirect": "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Ftoken%3Dsecret_nested"
        }"#,
    )
    .unwrap();

    let count = redact_json_value(&mut val, &opts);
    assert_eq!(count, 5);
    assert_eq!(
        val["url"],
        "https://api.example.com/oauth?token=[REDACTED]&secret=[REDACTED]&client_id=my_app"
    );
    assert_eq!(val["path"], "/v1/auth?access_token=[REDACTED]&user=alice");
    assert_eq!(
        val["links"][0],
        "https://cdn.example.com/file?api_key=[REDACTED]&download=1"
    );
    assert_eq!(
        val["oauth_redirect"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Ftoken%3D%5BREDACTED%5D"
    );
}

#[test]
fn redact_percent_encoded_nested_redirect_urls() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "standard": "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fsecret%3Dnested_sec%26ok%3D1",
            "lowercase_hex": "https://auth.com/login?redirect=https%3a%2f%2fapp.com%2fcb%3fsecret%3dnested_sec%26ok%3d1",
            "multi_secrets": "https://auth.com/login?client_id=123&redirect=https%3A%2F%2Fapp.com%2Fcb%3Ftoken%3Dtok_nested%26password%3Dpass_nested%26user%3Dalice&state=xyz",
            "with_fragment": "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fapi_key%3Dmykey%26step%3D2%23details#outer_frag",
            "standalone_params": "https://api.com/proxy?forward=secret%3Dtopsecret%26client%3Dweb",
            "relative_redirect": "https://app.com/login?next=%2Fdashboard%3Fapi_key%3Dmy_api_key%26tab%3D1"
        }"#,
    )
    .unwrap();

    let count = redact_json_value(&mut val, &opts);
    assert_eq!(count, 7);
    assert_eq!(
        val["standard"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fsecret%3D%5BREDACTED%5D%26ok%3D1"
    );
    assert_eq!(
        val["lowercase_hex"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fsecret%3D%5BREDACTED%5D%26ok%3D1"
    );
    assert_eq!(
        val["multi_secrets"],
        "https://auth.com/login?client_id=123&redirect=https%3A%2F%2Fapp.com%2Fcb%3Ftoken%3D%5BREDACTED%5D%26password%3D%5BREDACTED%5D%26user%3Dalice&state=xyz"
    );
    assert_eq!(
        val["with_fragment"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fapi_key%3D%5BREDACTED%5D%26step%3D2%23details#outer_frag"
    );
    assert_eq!(
        val["standalone_params"],
        "https://api.com/proxy?forward=secret%3D%5BREDACTED%5D%26client%3Dweb"
    );
    assert_eq!(
        val["relative_redirect"],
        "https://app.com/login?next=%2Fdashboard%3Fapi_key%3D%5BREDACTED%5D%26tab%3D1"
    );

    // Pass 2 Idempotency verification
    let count2 = redact_json_value(&mut val, &opts);
    assert_eq!(count2, 0);
    assert_eq!(
        val["standard"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fsecret%3D%5BREDACTED%5D%26ok%3D1"
    );
    assert_eq!(
        val["with_fragment"],
        "https://auth.com/login?redirect=https%3A%2F%2Fapp.com%2Fcb%3Fapi_key%3D%5BREDACTED%5D%26step%3D2%23details#outer_frag"
    );
}

#[test]
fn redact_json_stringified_nested_json() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "event": "login",
            "body": "{\"token\":\"abc12345\",\"password\":\"hunter2\",\"user\":\"alice\"}",
            "nested": "{\"redirect\":\"https://service.internal/oauth?secret=nested_sec&ok=true\"}"
        }"#,
    )
    .unwrap();

    let count = redact_json_value(&mut val, &opts);
    assert_eq!(count, 3);

    // Unpack inner body and verify
    let inner_body: serde_json::Value =
        serde_json::from_str(val["body"].as_str().unwrap()).unwrap();
    assert_eq!(inner_body["token"], "[REDACTED]");
    assert_eq!(inner_body["password"], "[REDACTED]");
    assert_eq!(inner_body["user"], "alice");

    // Unpack inner nested url and verify
    let inner_nested: serde_json::Value =
        serde_json::from_str(val["nested"].as_str().unwrap()).unwrap();
    assert_eq!(
        inner_nested["redirect"],
        "https://service.internal/oauth?secret=[REDACTED]&ok=true"
    );
}

#[test]
fn redact_json_malformed_strings_and_robustness() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "broken_json": "{\"token\": incomplete",
            "not_url": "How are you? I'm fine.",
            "broken_url": "https://example.com/??==&token=xyz",
            "empty": ""
        }"#,
    )
    .unwrap();

    // Must not panic
    let count = redact_json_value(&mut val, &opts);
    assert_eq!(val["broken_json"], "{\"token\": incomplete");
    assert_eq!(val["not_url"], "How are you? I'm fine.");
    assert_eq!(val["empty"], "");
    assert!(
        val["broken_url"]
            .as_str()
            .unwrap()
            .contains("token=[REDACTED]")
    );
    assert_eq!(count, 1);
}

#[test]
fn redact_flow_idempotent() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "api.example.test".into(),
        path: "/api?token=secret".into(),
        url: "https://api.example.test/api?token=secret".into(),
        request_headers: vec![("Cookie".into(), "sid=secret123".into())],
    });
    session.append_body(id, Direction::Request, br#"{"password":"secret"}"#);
    session.set_response(id, 200, vec![], None);
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "");
    let (sanitized1, report1) = redact_flow(&flow, &opts);
    assert_eq!(report1.total_redacted(), 3);

    // Second pass on already-redacted flow
    let (sanitized2, report2) = redact_flow(&sanitized1, &opts);
    assert_eq!(sanitized1.url, sanitized2.url);
    assert_eq!(sanitized1.request_body, sanitized2.request_body);
    assert_eq!(report2.total_redacted(), 0);
}

#[test]
fn redact_flow_and_json_idempotency_with_fragments_multi_pass() {
    let mut session = crate::session::Session::default();
    let target_url = "https://api.example.com:8443/auth/v2?user=alice&token=tok123&env=prod&cOoKiE=sess456#tab1?extra=ignored";
    let target_path = "/auth/v2?user=alice&token=tok123&env=prod&cOoKiE=sess456#tab1?extra=ignored";

    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "api.example.com".into(),
        path: target_path.into(),
        url: target_url.into(),
        request_headers: vec![
            ("Cookie".into(), "sid=secret123; user=alice".into()),
            ("Authorization".into(), "Bearer my_jwt_token".into()),
        ],
    });
    session.append_body(
        id,
        Direction::Request,
        br#"{
            "callback": "https://api.example.com:8443/auth/v2?user=alice&token=tok123&env=prod&cOoKiE=sess456#tab1?extra=ignored",
            "nested_endpoint": "https://service.internal/path?api_key=secretkey&page=1#heading?section=sec2",
            "plain_query": "token=tok999&user=bob"
        }"#,
    );
    session.set_response(id, 200, vec![], None);
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "");

    // --- Pass 1: First redaction pass ---
    let (pass1_flow, rep1) = redact_flow(&flow, &opts);
    // Query params in URL & path (token + cOoKiE = 2 each; report counts URL query params = 2)
    assert_eq!(rep1.redacted_query_params, 2);
    // Headers: Cookie sid + Authorization = 2
    assert_eq!(rep1.redacted_headers, 2);
    // Body fields: callback (token + cOoKiE = 2), nested_endpoint (api_key = 1), plain_query (token = 1) -> 4
    assert_eq!(rep1.redacted_body_fields, 4);
    assert_eq!(rep1.total_redacted(), 8);

    // Verify URL & Path: sensitive parameters redacted, fragments strictly preserved
    assert_eq!(
        pass1_flow.url,
        "https://api.example.com:8443/auth/v2?user=alice&token=[REDACTED]&env=prod&cOoKiE=[REDACTED]#tab1?extra=ignored"
    );
    assert_eq!(
        pass1_flow.path,
        "/auth/v2?user=alice&token=[REDACTED]&env=prod&cOoKiE=[REDACTED]#tab1?extra=ignored"
    );

    // Verify JSON body
    let parsed1: serde_json::Value = serde_json::from_slice(&pass1_flow.request_body).unwrap();
    assert_eq!(
        parsed1["callback"],
        "https://api.example.com:8443/auth/v2?user=alice&token=[REDACTED]&env=prod&cOoKiE=[REDACTED]#tab1?extra=ignored"
    );
    assert_eq!(
        parsed1["nested_endpoint"],
        "https://service.internal/path?api_key=[REDACTED]&page=1#heading?section=sec2"
    );
    assert_eq!(parsed1["plain_query"], "token=[REDACTED]&user=bob");

    // --- Pass 2: Redacting already-redacted flow ---
    let (pass2_flow, rep2) = redact_flow(&pass1_flow, &opts);
    assert_eq!(rep2.total_redacted(), 0, "Pass 2 must produce 0 redactions");
    assert_eq!(rep2.redacted_query_params, 0);
    assert_eq!(rep2.redacted_headers, 0);
    assert_eq!(rep2.redacted_body_fields, 0);

    // Exact byte-for-byte and string identity between Pass 1 and Pass 2
    assert_eq!(pass2_flow.url, pass1_flow.url);
    assert_eq!(pass2_flow.path, pass1_flow.path);
    assert_eq!(pass2_flow.request_headers, pass1_flow.request_headers);
    assert_eq!(pass2_flow.request_body, pass1_flow.request_body);

    let parsed2: serde_json::Value = serde_json::from_slice(&pass2_flow.request_body).unwrap();
    assert_eq!(parsed2["callback"], parsed1["callback"]);
    assert!(
        parsed2["callback"]
            .as_str()
            .unwrap()
            .ends_with("#tab1?extra=ignored"),
        "Fragment was destroyed on Pass 2!"
    );

    // --- Pass 3: Verification of stability across 3 passes ---
    let (pass3_flow, rep3) = redact_flow(&pass2_flow, &opts);
    assert_eq!(rep3.total_redacted(), 0, "Pass 3 must produce 0 redactions");
    assert_eq!(pass3_flow.url, pass2_flow.url);
    assert_eq!(pass3_flow.path, pass2_flow.path);
    assert_eq!(pass3_flow.request_headers, pass2_flow.request_headers);
    assert_eq!(pass3_flow.request_body, pass2_flow.request_body);
}

#[test]
fn redact_plain_unencoded_nested_urls_and_mixed_params() {
    let opts = RedactOptions::new(true, "");
    let mut val: serde_json::Value = serde_json::from_str(
        r#"{
            "single_nested": "https://auth.com/login?redirect=https://app.com/cb?token=secret",
            "mixed_outer_inner": "https://auth.com/login?app_id=42&redirect=https://app.com/cb?token=secret&env=staging",
            "nested_with_frag": "https://auth.com/login?redirect=https://app.com/cb?token=secret#section1?extra=ignored"
        }"#,
    )
    .unwrap();

    let count = redact_json_value(&mut val, &opts);
    assert_eq!(count, 3);

    // Verification of single nested URL
    let single = val["single_nested"].as_str().unwrap().to_string();
    assert!(!single.contains("secret"));
    assert_eq!(
        single,
        "https://auth.com/login?redirect=https://app.com/cb?token=[REDACTED]"
    );

    // Verification of mixed outer and inner query parameters
    let mixed = val["mixed_outer_inner"].as_str().unwrap().to_string();
    assert!(!mixed.contains("secret"));
    assert!(mixed.contains("app_id=42"));
    assert!(mixed.contains("env=staging"));
    assert_eq!(
        mixed,
        "https://auth.com/login?app_id=42&redirect=https://app.com/cb?token=[REDACTED]&env=staging"
    );

    // Verification of nested URL with fragment
    let with_frag = val["nested_with_frag"].as_str().unwrap().to_string();
    assert!(!with_frag.contains("secret"));
    assert_eq!(
        with_frag,
        "https://auth.com/login?redirect=https://app.com/cb?token=[REDACTED]#section1?extra=ignored"
    );

    // Idempotency on Pass 2 and Pass 3
    let count2 = redact_json_value(&mut val, &opts);
    assert_eq!(count2, 0);
    assert_eq!(val["single_nested"], single);
    assert_eq!(val["mixed_outer_inner"], mixed);
    assert_eq!(val["nested_with_frag"], with_frag);

    let count3 = redact_json_value(&mut val, &opts);
    assert_eq!(count3, 0);
}

#[test]
fn redact_query_param_permutations_and_edge_cases() {
    let opts = RedactOptions::new(true, "");

    // 1. Sensitive at start, middle, end
    let (out1, c1) = redact_url_query("https://example.com/api?token=sec1&keep=1", &opts);
    assert_eq!(c1, 1);
    assert_eq!(out1, "https://example.com/api?token=[REDACTED]&keep=1");

    let (out2, c2) = redact_url_query("https://example.com/api?keep=1&token=sec2", &opts);
    assert_eq!(c2, 1);
    assert_eq!(out2, "https://example.com/api?keep=1&token=[REDACTED]");

    let (out3, c3) = redact_url_query("https://example.com/api?a=1&password=sec3&b=2", &opts);
    assert_eq!(c3, 1);
    assert_eq!(out3, "https://example.com/api?a=1&password=[REDACTED]&b=2");

    // 2. Contiguous sensitive parameters
    let (out4, c4) = redact_url_query(
        "https://example.com/api?access_token=t1&refresh_token=t2&secret=s3",
        &opts,
    );
    assert_eq!(c4, 3);
    assert_eq!(
        out4,
        "https://example.com/api?access_token=[REDACTED]&refresh_token=[REDACTED]&secret=[REDACTED]"
    );

    // 3. Casing and delimiter variants in query string
    let (out5, c5) = redact_url_query(
        "https://example.com/api?X-Api-Key=k1&cOoKiE=c1&clientSecret=s1&session-id=sid1",
        &opts,
    );
    assert_eq!(c5, 4);
    assert_eq!(
        out5,
        "https://example.com/api?X-Api-Key=[REDACTED]&cOoKiE=[REDACTED]&clientSecret=[REDACTED]&session-id=[REDACTED]"
    );

    // 4. Empty value in sensitive parameter
    let (out6, c6) = redact_url_query("https://example.com/api?token=&user=alice", &opts);
    assert_eq!(c6, 1);
    assert_eq!(out6, "https://example.com/api?token=[REDACTED]&user=alice");

    // 5. Flag parameters without '='
    let (out7, c7) = redact_url_query("https://example.com/api?flag1&token=secret&flag2", &opts);
    assert_eq!(c7, 1);
    assert_eq!(out7, "https://example.com/api?flag1&token=[REDACTED]&flag2");

    // 6. Duplicate keys
    let (out8, c8) = redact_url_query("https://example.com/api?token=s1&user=bob&token=s2", &opts);
    assert_eq!(c8, 2);
    assert_eq!(
        out8,
        "https://example.com/api?token=[REDACTED]&user=bob&token=[REDACTED]"
    );

    // 7. Percent-encoded sensitive key (%74%6f%6b%65%6e == "token")
    let (out9, c9) = redact_url_query(
        "https://example.com/api?%74%6f%6b%65%6e=secret&other=val",
        &opts,
    );
    assert_eq!(c9, 1);
    assert_eq!(
        out9,
        "https://example.com/api?%74%6f%6b%65%6e=[REDACTED]&other=val"
    );

    // Idempotency: redacting output again produces 0 count and exact same string
    for out in [
        &out1, &out2, &out3, &out4, &out5, &out6, &out7, &out8, &out9,
    ] {
        let (pass2, count2) = redact_url_query(out, &opts);
        assert_eq!(count2, 0);
        assert_eq!(&pass2, out);
    }
}

#[test]
fn redact_form_urlencoded_request_body() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "auth.example.com".into(),
        path: "/oauth/token".into(),
        url: "https://auth.example.com/oauth/token".into(),
        request_headers: vec![(
            "Content-Type".into(),
            "application/x-www-form-urlencoded; charset=utf-8".into(),
        )],
    });
    session.append_body(
        id,
        Direction::Request,
        b"grant_type=password&username=alice&password=my_secret_pw&client_secret=sec_val&refresh_token=rt_999&scope=read",
    );
    session.set_response(id, 200, vec![], None);
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "");

    let (sanitized1, rep1) = redact_flow(&flow, &opts);
    assert_eq!(rep1.redacted_body_fields, 3);
    assert!(!rep1.unsanitizable_req_body);

    let body_str = std::str::from_utf8(&sanitized1.request_body).unwrap();
    assert!(!body_str.contains("my_secret_pw"));
    assert!(!body_str.contains("sec_val"));
    assert!(!body_str.contains("rt_999"));
    assert_eq!(
        body_str,
        "grant_type=password&username=alice&password=[REDACTED]&client_secret=[REDACTED]&refresh_token=[REDACTED]&scope=read"
    );

    // Pass 2 idempotency
    let (sanitized2, rep2) = redact_flow(&sanitized1, &opts);
    assert_eq!(rep2.total_redacted(), 0);
    assert_eq!(sanitized2.request_body, sanitized1.request_body);
}

#[test]
fn redact_options_parses_at_strict_token_and_with_strict() {
    let opts = RedactOptions::new(true, "phone, @strict, X-Custom-Sec");
    assert!(opts.enabled);
    assert!(opts.strict);
    assert_eq!(opts.extra_fields, vec!["phone", "x-custom-sec"]);
    assert!(!opts.is_sensitive_field("@strict"));
    assert!(opts.is_sensitive_field("phone"));
    assert!(opts.is_sensitive_header("x-custom-sec"));

    let roundtrip = RedactOptions::new(true, &opts.to_wire_fields());
    assert_eq!(roundtrip, opts);

    let via_builder = RedactOptions::new(true, "phone").with_strict(true);
    assert!(via_builder.strict);
    assert_eq!(via_builder.extra_fields, vec!["phone"]);
}

#[test]
fn redact_multipart_form_data_fields_filenames_and_nested_parts() {
    let boundary = "----ZniffBoundary7MA4YWxkTrZu0gW";
    let multipart_body = format!(
        "--{boundary}\r\n\
Content-Disposition: form-data; name=\"username\"\r\n\r\n\
alice\r\n\
--{boundary}\r\n\
Content-Disposition: form-data; name=\"password\"\r\n\r\n\
hunter2\r\n\
--{boundary}\r\n\
Content-Disposition: form-data; name=\"upload\"; filename=\"client_secret.pem\"\r\n\
Content-Type: application/x-pem-file\r\n\r\n\
PRIVATE_KEY_MATERIAL\r\n\
--{boundary}\r\n\
Content-Disposition: form-data; name=\"metadata\"\r\n\
Content-Type: application/json\r\n\r\n\
{{\"access_token\":\"tok_999\",\"role\":\"admin\"}}\r\n\
--{boundary}\r\n\
Content-Disposition: form-data; name=\"params\"\r\n\
Content-Type: application/x-www-form-urlencoded\r\n\r\n\
api_key=sec_key_1&lang=zh\r\n\
--{boundary}--\r\n"
    );

    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "upload.example.com".into(),
        path: "/v1/submit".into(),
        url: "https://upload.example.com/v1/submit".into(),
        request_headers: vec![(
            "Content-Type".into(),
            format!("multipart/form-data; boundary=\"{boundary}\""),
        )],
    });
    session.append_body(id, Direction::Request, multipart_body.as_bytes());
    session.set_response(id, 200, vec![], None);
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let opts = RedactOptions::new(true, "");
    let (sanitized, rep) = redact_flow(&flow, &opts);

    // password + client_secret.pem + metadata.access_token + params.api_key = 4
    assert_eq!(rep.redacted_body_fields, 4);
    assert!(!rep.unsanitizable_req_body);
    assert!(!rep.strict_masked_req_body);

    let text = std::str::from_utf8(&sanitized.request_body).unwrap();
    assert!(text.contains("alice"), "{text}");
    assert!(text.contains("\"role\":\"admin\""), "{text}");
    assert!(text.contains("lang=zh"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!text.contains("PRIVATE_KEY_MATERIAL"), "{text}");
    assert!(!text.contains("tok_999"), "{text}");
    assert!(!text.contains("sec_key_1"), "{text}");
    assert!(text.contains(&format!("--{boundary}--")), "{text}");

    // Valid multipart structure still parses through present::multipart_pairs
    let ct = crate::present::content_type(&sanitized.request_headers);
    let pairs = crate::present::multipart_pairs(ct, &sanitized.request_body).unwrap();
    assert!(pairs.iter().any(|(k, v)| k == "username" && v == "alice"));
    assert!(
        pairs
            .iter()
            .any(|(k, v)| k == "password" && v == "[REDACTED]")
    );

    // Pass 2 idempotency
    let (sanitized2, rep2) = redact_flow(&sanitized, &opts);
    assert_eq!(rep2.total_redacted(), 0);
    assert_eq!(sanitized2.request_body, sanitized.request_body);
}

#[test]
fn redact_strict_masks_binary_and_unstructured_bodies_idempotently() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "files.example.com".into(),
        path: "/raw".into(),
        url: "https://files.example.com/raw".into(),
        request_headers: vec![("Content-Type".into(), "text/plain".into())],
    });
    session.append_body(id, Direction::Request, b"unstructured secret prose");
    session.set_response(
        id,
        200,
        vec![("Content-Type".into(), "application/octet-stream".into())],
        None,
    );
    session.append_body(id, Direction::Response, &[0xff, 0x00, 0xfe, 0x01]);
    session.mark_finished(id);

    let flow = session.hydrated(id).unwrap();
    let strict_opts = RedactOptions::new(true, "@strict");
    let (sanitized, rep) = redact_flow(&flow, &strict_opts);

    assert_eq!(sanitized.request_body, STRICT_REDACTED_BODY);
    assert_eq!(sanitized.response_body, STRICT_REDACTED_BODY);
    assert_eq!(rep.redacted_body_fields, 2);
    assert!(!rep.unsanitizable_req_body);
    assert!(!rep.unsanitizable_res_body);
    assert!(rep.strict_masked_req_body);
    assert!(rep.strict_masked_res_body);
    assert!(rep.has_strict_masked_body());
    assert!(
        sanitized
            .comment
            .contains("[REDACTED; req/res body omitted in strict mode]"),
        "comment={}",
        sanitized.comment
    );

    // Pass 2 idempotency
    let (sanitized2, rep2) = redact_flow(&sanitized, &strict_opts);
    assert_eq!(rep2.total_redacted(), 0);
    assert_eq!(sanitized2.request_body, sanitized.request_body);
    assert_eq!(sanitized2.response_body, sanitized.response_body);
    assert_eq!(sanitized2.comment, sanitized.comment);
}

#[test]
fn stack_and_long_key_matching_handles_prefixes_extras_and_fallback() {
    let opts = RedactOptions::new(true, "Custom_Key-One");
    assert!(opts.is_sensitive_header("X-Api-Key"));
    assert!(opts.is_sensitive_field("X-Api-Key"));
    assert!(opts.is_sensitive_field("client-secret"));
    assert!(opts.is_sensitive_field("access_token"));
    assert!(opts.is_sensitive_field("custom-key_one"));
    assert!(opts.is_sensitive_header("CUSTOM_KEY_ONE"));
    assert!(!opts.is_sensitive_field("username"));
    assert!(!opts.is_sensitive_field("   "));

    // Exact 128-byte and >128-byte heap fallback keys
    let exact_128 = format!("{}password", "-".repeat(120));
    assert_eq!(exact_128.len(), 128);
    assert!(opts.is_sensitive_field(&exact_128));

    let long_sensitive = format!("{}x_auth_token", "_".repeat(130));
    assert!(long_sensitive.len() > 128);
    assert!(opts.is_sensitive_field(&long_sensitive));
    assert!(opts.is_sensitive_header(&long_sensitive));

    let long_benign = "public_field_".repeat(12);
    assert!(long_benign.len() > 128);
    assert!(!opts.is_sensitive_field(&long_benign));
}
