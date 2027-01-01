use super::timing::{format_count, local_offset_secs};
use super::*;
use crate::session::{FlowDraft, Protocol, Session};

#[test]
fn curl_quotes_and_skips_host() {
    let command = curl_command(&sample_flow());
    assert!(command.starts_with("curl -X 'POST' 'https://example.com/v1?q=a%20b&n=1'"));
    assert!(!command.contains("Host:"));
    assert!(command.contains("--data-binary '{\"a\":1}'"));
}

#[test]
fn port_rejects_zero_and_blank() {
    assert_eq!(parse_port("8877"), Some(8877));
    assert_eq!(parse_port(" 80 "), Some(80));
    assert_eq!(parse_port("0"), None);
    assert_eq!(parse_port(""), None);
    assert_eq!(parse_port("65536"), None);
}

#[test]
fn snippets_env_and_curl_round_trip() {
    let flow = sample_flow();
    let fetch = fetch_snippet(&flow);
    assert!(fetch.contains("fetch(\"https://example.com/v1?q=a%20b&n=1\""));
    assert!(fetch.contains("\"Content-Type\""));
    assert!(!fetch.contains("Host"));
    let python = python_requests(&flow);
    assert!(python.contains("import requests"));
    assert!(python.contains("\"POST\","));
    let env = proxy_env_export(8877, "/tmp/zniff/ca.crt");
    assert!(env.contains("export https_proxy=http://127.0.0.1:8877"));
    assert!(env.contains("export ALL_PROXY=http://127.0.0.1:8877"));
    assert!(env.contains("export NODE_EXTRA_CA_CERTS='/tmp/zniff/ca.crt'"));
    assert!(env.contains("export CARGO_HTTP_CAINFO='/tmp/zniff/ca.crt'"));
    assert!(env.contains("export DENO_CERT='/tmp/zniff/ca.crt'"));
    assert!(env.contains(
        "export JAVA_TOOL_OPTIONS='-Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=8877 -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=8877'"
    ));
    let auth_env = proxy_env_export_with_auth(8877, "/tmp/zniff/ca.crt", "alice:p@ss:1");
    assert!(auth_env.contains("export https_proxy=http://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert!(auth_env.contains("export ALL_PROXY=http://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert_eq!(socks5_proxy_url(8877, ""), "socks5h://127.0.0.1:8877");
    assert_eq!(
        socks5_proxy_url(8877, "alice:p@ss:1"),
        "socks5h://alice:p%40ss%3A1@127.0.0.1:8877"
    );
    let socks_env = proxy_env_socks5_export_with_auth(8877, "/tmp/zniff/ca.crt", "alice:p@ss:1");
    assert!(socks_env.contains("export https_proxy=http://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert!(socks_env.contains("export ALL_PROXY=socks5h://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert!(socks_env.contains("export all_proxy=socks5h://alice:p%40ss%3A1@127.0.0.1:8877"));
    let curl_socks = curl_socks5_command(&flow, 8877, "alice:p@ss:1");
    assert!(curl_socks.ends_with(" -x 'socks5h://alice:p%40ss%3A1@127.0.0.1:8877'"));
    assert_eq!(parse_repeat_count(""), 5);
    assert_eq!(parse_repeat_count("0"), 1);
    assert_eq!(parse_repeat_count("12"), 12);
    assert_eq!(parse_repeat_count("999"), 100);
    assert_eq!(parse_repeat_concurrency(""), 1);
    assert_eq!(parse_repeat_concurrency("0"), 1);
    assert_eq!(parse_repeat_concurrency("4"), 4);
    assert_eq!(parse_repeat_concurrency("99"), 20);
    assert_eq!(parse_repeat_interval_ms(""), 200);
    assert_eq!(parse_repeat_interval_ms("0"), 0);
    assert_eq!(parse_repeat_interval_ms("500"), 500);
    assert_eq!(parse_repeat_interval_ms("120000"), 60_000);
    assert!(message_matches_filter(
        "客户端 文本",
        "{\"op\":\"sub\"}",
        "sub",
        1,
        1
    ));
    assert!(!message_matches_filter(
        "客户端 文本",
        "{\"op\":\"sub\"}",
        "sub",
        2,
        1
    ));
    assert!(!message_matches_filter(
        "客户端 文本",
        "{\"op\":\"sub\"}",
        "sub",
        1,
        2
    ));
    assert!(message_matches_filter("源站 ping", "", "", 2, 3));
    assert_eq!(bytes(512), "512 B");
    assert_eq!(bytes(2048), "2.0 KB");
    let parsed = parse_curl(
        "curl -X POST 'https://example.com/v1' -H 'Accept: text/plain' --data-raw '{\"a\":1}'",
    )
    .unwrap();
    assert_eq!(parsed.method, "POST");
    assert_eq!(parsed.url, "https://example.com/v1");
    assert_eq!(parsed.headers, vec![("Accept".into(), "text/plain".into())]);
    assert_eq!(parsed.body, "{\"a\":1}");
    let implied = parse_curl("curl https://example.com/v1 -d hi").unwrap();
    assert_eq!(implied.method, "POST");
    assert_eq!(implied.body, "hi");
}

#[test]
fn rust_and_go_snippets_and_serde_struct() {
    let mut session = crate::session::Session::default();
    let id = session.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http2,
        method: "POST".into(),
        host: "api.example.com".into(),
        path: "/v1/items".into(),
        url: "https://api.example.com/v1/items".into(),
        request_headers: vec![
            ("Host".into(), "api.example.com".into()),
            ("Content-Type".into(), "application/json".into()),
            ("X-Trace".into(), "t1".into()),
        ],
    });
    session.append_body(id, crate::session::Direction::Request, br#"{"name":"box"}"#);
    let flow = session.get(id).unwrap().clone();

    let rust_code = rust_reqwest(&flow);
    assert!(rust_code.contains("reqwest::Method::POST"));
    assert!(rust_code.contains("\"https://api.example.com/v1/items\""));
    assert!(rust_code.contains(".header(\"Content-Type\", \"application/json\")"));
    assert!(!rust_code.contains("\"Host\""));
    assert!(rust_code.contains(".body(\"{\\\"name\\\":\\\"box\\\"}\")"));

    let go_code = go_http(&flow);
    assert!(go_code.contains("\"net/http\""));
    assert!(go_code.contains("\"strings\""));
    assert!(go_code.contains("http.NewRequest(\"POST\", \"https://api.example.com/v1/items\""));
    assert!(go_code.contains("req.Header.Set(\"X-Trace\", \"t1\")"));

    let rust_struct = rust_serde_struct(
        r#"{"userId": 42, "type": "admin", "1st-tag": true, "profile": {"display_name": "Ada"}}"#,
    )
    .unwrap();
    assert!(rust_struct.contains("use serde::{Deserialize, Serialize};"));
    assert!(rust_struct.contains("pub struct Profile {"));
    assert!(rust_struct.contains("pub display_name: String,"));
    assert!(rust_struct.contains("pub struct Response {"));
    assert!(rust_struct.contains("#[serde(rename = \"userId\")]"));
    assert!(rust_struct.contains("pub user_id: i64,"));
    assert!(rust_struct.contains("pub r#type: String,"));
    assert!(rust_struct.contains("#[serde(rename = \"1st-tag\")]"));
    assert!(rust_struct.contains("pub f_1st_tag: bool,"));
    assert!(rust_serde_struct("123").is_none());

    assert_eq!(hex_dump_raw(&[]), "");
    assert_eq!(hex_dump_raw(&[0x00, 0xab, 0xff]), "00 ab ff");
    let two_lines: Vec<u8> = (0u8..18).collect();
    assert_eq!(
        hex_dump_raw(&two_lines),
        "00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f\n10 11"
    );
    assert!(local_offset_secs().abs() <= 14 * 3600);
}

#[test]
fn ws_message_detection_and_direction_filtering() {
    // Both Chinese and English labels are identified as WS messages
    assert!(is_ws_message("客户端 文本"));
    assert!(is_ws_message("client text"));
    assert!(is_ws_message("源站 二进制"));
    assert!(is_ws_message("origin binary"));
    assert!(is_ws_message("↑ 客户端"));
    assert!(is_ws_message("↓ origin"));

    // Direction helpers
    assert!(is_ws_client_message("客户端 文本"));
    assert!(is_ws_client_message("client text"));
    assert!(is_ws_client_message("↑ 客户端"));
    assert!(!is_ws_client_message("源站 二进制"));
    assert!(!is_ws_client_message("origin binary"));

    assert!(is_ws_origin_message("源站 二进制"));
    assert!(is_ws_origin_message("origin binary"));
    assert!(is_ws_origin_message("↓ origin"));
    assert!(!is_ws_origin_message("客户端 文本"));
    assert!(!is_ws_origin_message("client text"));

    // SSE events and truncated markers are NOT WS messages
    assert!(!is_ws_message("message"));
    assert!(!is_ws_message("ping_event"));
    assert!(!is_ws_message("…"));

    // Direction filtering with English and Chinese labels
    assert!(message_matches_filter(
        "client text",
        "{\"cmd\":\"login\"}",
        "",
        1,
        0
    ));
    assert!(!message_matches_filter(
        "client text",
        "{\"cmd\":\"login\"}",
        "",
        2,
        0
    ));
    assert!(message_matches_filter("origin binary", "", "", 2, 2));
    assert!(!message_matches_filter("origin binary", "", "", 1, 2));
    assert!(message_matches_filter("客户端 文本", "hello", "", 1, 1));
    assert!(!message_matches_filter("源站 文本", "hello", "", 1, 1));
}

#[test]
fn rust_string_escapes_all_ascii_control_characters() {
    // 1. Single control character verification (0x00..=0x1F and 0x7F)
    for b in 0u8..=0x1f {
        let s = (b as char).to_string();
        let lit = rust_string(&s);
        assert!(lit.starts_with('"') && lit.ends_with('"'));
        assert!(
            !lit.contains(r"\b"),
            "Byte 0x{:02x} must not emit \\b: {}",
            b,
            lit
        );
        assert!(
            !lit.contains(r"\f"),
            "Byte 0x{:02x} must not emit \\f: {}",
            b,
            lit
        );
        assert!(
            !lit.contains(r"\u00"),
            "Byte 0x{:02x} must not emit unbraced \\u00: {}",
            b,
            lit
        );
    }

    // 2. Exact token assertions
    assert_eq!(rust_string(""), "\"\"");
    assert_eq!(rust_string("\0"), "\"\\0\"");
    assert_eq!(rust_string("\x08"), "\"\\u{8}\"");
    assert_eq!(rust_string("\x0c"), "\"\\u{c}\"");
    assert_eq!(rust_string("\t"), "\"\\t\"");
    assert_eq!(rust_string("\n"), "\"\\n\"");
    assert_eq!(rust_string("\r"), "\"\\r\"");
    assert_eq!(rust_string("\""), "\"\\\"\"");
    assert_eq!(rust_string("\\"), "\"\\\\\"");
    assert_eq!(rust_string("'"), "\"'\"");
    assert_eq!(
        rust_string("hello\x08world\x0c!"),
        "\"hello\\u{8}world\\u{c}!\""
    );
    assert_eq!(rust_string("中文测试 🦀"), "\"中文测试 🦀\"");
}

#[test]
fn rust_reqwest_and_serde_struct_control_characters() {
    let mut session = Session::default();
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "CUSTOM\x08".into(),
        host: "api.example.com".into(),
        path: "/v1/\x08\x0c".into(),
        url: "https://api.example.com/v1/\x08\x0c".into(),
        request_headers: vec![("X-Ctrl\x01".into(), "val\x08\x0c\r\n\t".into())],
    });
    session.append_body(
        id,
        crate::session::Direction::Request,
        b"payload\x08\x0c\0end",
    );
    let flow = session.get(id).unwrap().clone();

    let code = rust_reqwest(&flow);
    assert!(code.contains("\"CUSTOM\\u{8}\""));
    assert!(code.contains("\"https://api.example.com/v1/\\u{8}\\u{c}\""));
    assert!(code.contains(".header(\"X-Ctrl\\u{1}\", \"val\\u{8}\\u{c}\\r\\n\\t\")"));
    assert!(code.contains(".body(\"payload\\u{8}\\u{c}\\0end\")"));
    assert!(!code.contains(r"\b"));
    assert!(!code.contains(r"\f"));

    let rust_struct = rust_serde_struct(r#"{"key\b1": 1, "key\f2": "val"}"#).unwrap();
    assert!(rust_struct.contains(r#"#[serde(rename = "key\u{8}1")]"#));
    assert!(rust_struct.contains(r#"#[serde(rename = "key\u{c}2")]"#));
    assert!(!rust_struct.contains(r"\b"));
    assert!(!rust_struct.contains(r"\f"));
}

#[test]
fn format_count_large_values_drop_decimal() {
    assert_eq!(format_count(0), "0 B");
    assert_eq!(format_count(1023), "1,023 B");
    assert_eq!(format_count(1024), "1.0 KB");
    assert_eq!(format_count(99 * 1024), "99.0 KB");
    assert_eq!(format_count(100 * 1024), "100 KB");
    assert_eq!(format_count(256 * 1024), "256 KB");
    assert_eq!(format_count(1023 * 1024), "1,023 KB");
    assert_eq!(format_count(1024 * 1024), "1.0 MB");
    assert_eq!(format_count(99 * 1024 * 1024), "99.0 MB");
    assert_eq!(format_count(100 * 1024 * 1024), "100 MB");
    assert_eq!(format_count(1024 * 1024 * 1024), "1,024 MB");

    assert_eq!(format_thousands(0), "0");
    assert_eq!(format_thousands(44), "44");
    assert_eq!(format_thousands(999), "999");
    assert_eq!(format_thousands(1000), "1,000");
    assert_eq!(format_thousands(1545), "1,545");
    assert_eq!(format_thousands(1_234_567), "1,234,567");

    assert_eq!(format_exact_bytes(0), "0 B");
    assert_eq!(format_exact_bytes(11), "11 B");
    assert_eq!(format_exact_bytes(12_698), "12,698 B");
    assert_eq!(format_exact_bytes(1_048_576), "1,048,576 B");
}

#[test]
fn py_string_escapes_trailing_quotes_crlf_and_control_chars() {
    assert_eq!(codegen::py_string("ends-with-'"), r#""ends-with-'""#);
    assert_eq!(
        codegen::py_string("triple ''' quotes"),
        r#""triple ''' quotes""#
    );
    assert_eq!(
        codegen::py_string("line1\r\nline2\t\"\\"),
        r#""line1\r\nline2\t\"\\""#
    );
    assert_eq!(
        codegen::py_string("nul\0and7\x07\x7f"),
        r#""nul\x00and7\x07\x7f""#
    );
}

#[test]
fn codegen_handles_digit_leading_keys_and_avoids_rust_prelude_shadowing() {
    let sample = r#"{
        "1st_stage": {"ok": true},
        "string": {"label": "hi"},
        "vec": [{"n": 1}],
        "option": {"flag": null},
        "result": {"code": 200},
        "box": {"size": 4}
    }"#;
    let ts = typescript_interface(sample).unwrap();
    assert!(ts.contains("export interface N1stStage {"), "{ts}");
    assert!(ts.contains("\"1st_stage\": N1stStage;"), "{ts}");

    let rs = rust_serde_struct(sample).unwrap();
    assert!(rs.contains("pub struct N1stStage {"), "{rs}");
    assert!(rs.contains("pub struct StringValue {"), "{rs}");
    assert!(rs.contains("pub struct VecValue {"), "{rs}");
    assert!(rs.contains("pub struct OptionValue {"), "{rs}");
    assert!(rs.contains("pub struct ResultValue {"), "{rs}");
    assert!(rs.contains("pub struct BoxValue {"), "{rs}");
    assert!(!rs.contains("pub struct String {"), "{rs}");
    assert!(!rs.contains("pub struct Vec {"), "{rs}");
    assert!(!rs.contains("pub struct Option {"), "{rs}");
}

#[test]
fn parse_curl_handles_line_continuations_ansi_c_quotes_and_non_request_flags() {
    // Multi-line cURL with both \\\n and \\\r\n continuations and '\'' single-quote escape
    let multiline = concat!(
        "curl -X POST 'https://api.example.com/it'\\''s' \\\n",
        "  -o /tmp/out.json --connect-timeout 5 \\\r\n",
        "  -m 10 --write-out '%{http_code}' \\\n",
        "  -H 'Content-Type: application/json' \\\r\n",
        "  --data-raw '{\"ok\":true}'"
    );
    let req = parse_curl(multiline).unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.url, "https://api.example.com/it's");
    assert_eq!(
        req.headers,
        vec![("Content-Type".into(), "application/json".into())]
    );
    assert_eq!(req.body, "{\"ok\":true}");

    // Chrome DevTools "Copy as cURL (bash)" ANSI-C $'...' quoting + unquoted \x escapes
    let chrome_curl = r#"curl https://api.example.com/search\?q=1\&p=2 -H $'X-Note: it\'s\tok' --data-raw $'line1\r\n\xe4\xb8\xad\u6587' --output=/tmp/ignored.bin --max-time=30"#;
    let req2 = parse_curl(chrome_curl).unwrap();
    assert_eq!(req2.method, "POST");
    assert_eq!(req2.url, "https://api.example.com/search?q=1&p=2");
    assert_eq!(req2.headers, vec![("X-Note".into(), "it's\tok".into())]);
    assert_eq!(req2.body, "line1\r\n中文");
}

#[test]
fn parse_curl_supports_json_head_multi_data_urlencode_and_get() {
    // 1. --json <data> and --json=<data>: POST default + Content-Type & Accept defaults
    let json_req =
        parse_curl(r#"curl --json '{"name":"zniff","v":1}' https://api.example.com/v1/apps"#)
            .unwrap();
    assert_eq!(json_req.method, "POST");
    assert_eq!(json_req.url, "https://api.example.com/v1/apps");
    assert_eq!(json_req.body, r#"{"name":"zniff","v":1}"#);
    assert_eq!(
        json_req.headers,
        vec![
            ("Content-Type".into(), "application/json".into()),
            ("Accept".into(), "application/json".into()),
        ]
    );

    // --json=<data> with explicit -X PATCH and case-insensitive pre-existing headers (even after --json)
    let json_override = parse_curl(
        r#"curl --json='{"patched":true}' -X PATCH -H 'content-type: application/merge-patch+json' -H 'ACCEPT: application/problem+json' https://api.example.com/v1/apps/1"#,
    )
    .unwrap();
    assert_eq!(json_override.method, "PATCH");
    assert_eq!(json_override.body, r#"{"patched":true}"#);
    assert_eq!(
        json_override.headers,
        vec![
            ("content-type".into(), "application/merge-patch+json".into()),
            ("ACCEPT".into(), "application/problem+json".into()),
        ]
    );

    // 2. -I / --head (and combined -sI) + -X override
    let head_short = parse_curl("curl -I https://example.com/healthz").unwrap();
    assert_eq!(head_short.method, "HEAD");
    assert_eq!(head_short.url, "https://example.com/healthz");
    assert!(head_short.body.is_empty());

    let head_long = parse_curl("curl --head https://example.com/healthz").unwrap();
    assert_eq!(head_long.method, "HEAD");

    let head_combined = parse_curl("curl -sIL https://example.com/healthz").unwrap();
    assert_eq!(head_combined.method, "HEAD");

    let head_explicit = parse_curl("curl -I -X GET https://example.com/healthz").unwrap();
    assert_eq!(head_explicit.method, "GET");

    // 3. Multiple -d / --data* flags joined with `&`, while single segment stays verbatim
    let multi_d = parse_curl(
        "curl https://example.com/form -d 'a=1' --data 'b=2' --data-raw 'c=3' --data-binary 'd=4' --data-ascii 'e=5'",
    )
    .unwrap();
    assert_eq!(multi_d.method, "POST");
    assert_eq!(multi_d.body, "a=1&b=2&c=3&d=4&e=5");

    let single_d = parse_curl("curl https://example.com/raw -d 'plain-body-no-amp'").unwrap();
    assert_eq!(single_d.method, "POST");
    assert_eq!(single_d.body, "plain-body-no-amp");

    // 4. --data-urlencode (name=content, =content, bare content, and inline --data-urlencode=...)
    let urlencoded = parse_curl(
        "curl https://example.com/submit --data-urlencode 'q=hello world & 100%' --data-urlencode '=raw=val' --data-urlencode='bare text' -d 'ok=1'",
    )
    .unwrap();
    assert_eq!(urlencoded.method, "POST");
    assert_eq!(
        urlencoded.body,
        "q=hello%20world%20%26%20100%25&raw%3Dval&bare%20text&ok=1"
    );

    // 5. -G / --get moves data to URL query (? or &), preserves #fragment, clears body, defaults to GET (unless -X)
    let get_fresh = parse_curl(
        "curl -G https://api.example.com/search#results -d 'page=2' --data-urlencode 'tag=a&b'",
    )
    .unwrap();
    assert_eq!(get_fresh.method, "GET");
    assert_eq!(
        get_fresh.url,
        "https://api.example.com/search?page=2&tag=a%26b#results"
    );
    assert!(get_fresh.body.is_empty());

    let get_existing_q = parse_curl(
        "curl --get 'https://api.example.com/search?lang=zh' -d 'limit=20' -d 'sort=desc'",
    )
    .unwrap();
    assert_eq!(get_existing_q.method, "GET");
    assert_eq!(
        get_existing_q.url,
        "https://api.example.com/search?lang=zh&limit=20&sort=desc"
    );
    assert!(get_existing_q.body.is_empty());

    let get_explicit_post =
        parse_curl("curl -G -X POST https://api.example.com/search -d 'dry_run=1'").unwrap();
    assert_eq!(get_explicit_post.method, "POST");
    assert_eq!(
        get_explicit_post.url,
        "https://api.example.com/search?dry_run=1"
    );
    assert!(get_explicit_post.body.is_empty());
    assert!(get_explicit_post.form_parts.is_empty());
}

#[test]
fn parse_curl_supports_form_and_form_string_with_type_and_filename() {
    let upload = parse_curl(concat!(
        "curl https://api.vicanso.dev/v1/upload \\\n",
        "  -H 'Authorization: Bearer tok' \\\n",
        "  -F 'title=release;notes' \\\n",
        "  --form 'meta={\"env\":\"prod\"};type=application/json; charset=utf-8' \\\n",
        "  -F 'avatar=@\"/tmp/my docs/pic;1.png\";filename=\"hero;2.png\";type=image/png' \\\n",
        "  --form-string 'mention=@literal_user;type=text/fake'"
    ))
    .expect("parse multipart curl");

    assert_eq!(upload.method, "POST");
    assert_eq!(upload.url, "https://api.vicanso.dev/v1/upload");
    assert_eq!(
        upload.headers,
        vec![("Authorization".into(), "Bearer tok".into())]
    );
    assert!(upload.body.is_empty());
    assert_eq!(
        upload.form_parts,
        vec![
            CurlFormPart {
                name: "title".into(),
                kind: CurlFormPartKind::Text,
                value: "release;notes".into(),
                filename: None,
                content_type: None,
            },
            CurlFormPart {
                name: "meta".into(),
                kind: CurlFormPartKind::Text,
                value: r#"{"env":"prod"}"#.into(),
                filename: None,
                content_type: Some("application/json; charset=utf-8".into()),
            },
            CurlFormPart {
                name: "avatar".into(),
                kind: CurlFormPartKind::File,
                value: "/tmp/my docs/pic;1.png".into(),
                filename: Some("hero;2.png".into()),
                content_type: Some("image/png".into()),
            },
            CurlFormPart {
                name: "mention".into(),
                kind: CurlFormPartKind::Text,
                value: "@literal_user;type=text/fake".into(),
                filename: None,
                content_type: None,
            },
        ]
    );

    let put_form = parse_curl(
        "curl -X PUT --form='file=@/tmp/a.bin' --form-string='raw=@keep' https://upload.vicanso.dev/put",
    )
    .expect("parse put form");
    assert_eq!(put_form.method, "PUT");
    assert_eq!(put_form.form_parts.len(), 2);
    assert_eq!(put_form.form_parts[0].kind, CurlFormPartKind::File);
    assert_eq!(put_form.form_parts[0].value, "/tmp/a.bin");
    assert_eq!(put_form.form_parts[1].kind, CurlFormPartKind::Text);
    assert_eq!(put_form.form_parts[1].value, "@keep");

    let inline_short =
        parse_curl("curl -Fkey=val https://api.vicanso.dev/inline").expect("inline -F");
    assert_eq!(inline_short.method, "POST");
    assert_eq!(
        inline_short.form_parts,
        vec![CurlFormPart {
            name: "key".into(),
            kind: CurlFormPartKind::Text,
            value: "val".into(),
            filename: None,
            content_type: None,
        }]
    );
}

#[test]
fn expanded_runtime_ca_env_exports_cover_jvm_python_node_go_and_curl() {
    let spec = RuntimeEnvSpec {
        port: 8877,
        cert_path: "/Users/dev/.zniff/ca.crt",
        proxy_auth: "alice:p@ss:1",
        truststore_path: None,
    };
    let jvm = runtime_ca_env_exports(RuntimeSnippetTarget::Jvm, &spec);
    assert!(jvm.contains("export HTTP_PROXY=http://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert!(jvm.contains("-Djavax.net.ssl.trustStore=/Users/dev/.zniff/zniff-jvm-truststore.p12"));
    assert!(jvm.contains("-Djavax.net.ssl.trustStorePassword=changeit"));
    assert!(jvm.contains("-Djavax.net.ssl.trustStoreType=PKCS12"));
    assert!(jvm.contains("export GRADLE_OPTS="));
    assert!(jvm.contains("export MAVEN_OPTS="));

    let py = runtime_ca_env_exports(RuntimeSnippetTarget::Python, &spec);
    assert!(py.contains("export PIP_CERT='/Users/dev/.zniff/ca.crt'"));
    assert!(py.contains("export REQUESTS_CA_BUNDLE='/Users/dev/.zniff/ca.crt'"));
    assert!(py.contains("export SSL_CERT_FILE='/Users/dev/.zniff/ca.crt'"));

    let node = runtime_ca_env_exports(RuntimeSnippetTarget::Node, &spec);
    assert!(node.contains("export NODE_EXTRA_CA_CERTS='/Users/dev/.zniff/ca.crt'"));
    assert!(node.contains("export NODE_USE_ENV_PROXY=1"));
    assert!(node.contains("export DENO_CERT='/Users/dev/.zniff/ca.crt'"));

    let go = runtime_ca_env_exports(RuntimeSnippetTarget::Go, &spec);
    assert!(go.contains("export SSL_CERT_FILE='/Users/dev/.zniff/ca.crt'"));
    assert!(go.contains("export GIT_SSL_CAINFO='/Users/dev/.zniff/ca.crt'"));
    assert!(go.contains("export CURL_CA_BUNDLE='/Users/dev/.zniff/ca.crt'"));

    let curl = runtime_ca_env_exports(RuntimeSnippetTarget::Curl, &spec);
    assert!(curl.contains("export http_proxy=http://alice:p%40ss%3A1@127.0.0.1:8877"));
    assert!(curl.contains("export CURL_CA_BUNDLE='/Users/dev/.zniff/ca.crt'"));

    let term = proxied_terminal_exports(
        8877,
        "/Users/dev/.zniff/ca.crt",
        Some("/Users/dev/my data/zniff-jvm-truststore.p12"),
        "",
    );
    assert!(
        term.contains("-Djavax.net.ssl.trustStore=\"/Users/dev/my data/zniff-jvm-truststore.p12\"")
    );
    assert!(term.contains("export PIP_CERT='/Users/dev/.zniff/ca.crt'"));
    assert!(term.contains("export NODE_USE_ENV_PROXY=1"));
}
