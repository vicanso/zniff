use std::time::SystemTime;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{Direction, FlowDraft, Protocol};

use crate::host_bridge::HostEvent;
use crate::state::DetailSection;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

// Valid minimal 1x1 transparent PNG.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

struct WriteFlowSpec<'a> {
    method: &'a str,
    host: &'a str,
    path: &'a str,
    req_headers: Vec<(String, String)>,
    req_body: &'a [u8],
    res_headers: Vec<(String, String)>,
    res_body: &'a [u8],
}

fn write_flow(sink: &RingLogSink, spec: WriteFlowSpec<'_>) -> u64 {
    let url = format!("https://{}{}", spec.host, spec.path);
    let id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: spec.method.to_string(),
                    host: spec.host.to_string(),
                    path: spec.path.to_string(),
                    url,
                    request_headers: spec.req_headers,
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create flow");
    if !spec.req_body.is_empty() {
        let _ = sink.append_body_chunk(
            id,
            Direction::Request,
            spec.req_body.len() as u64,
            spec.req_body,
            65536,
            true,
        );
    }
    sink.append_flow_updated(
        id,
        &RingFlowUpdate {
            response: Some(RingResponseHead {
                status: 200,
                response_at: SystemTime::now(),
                headers: spec.res_headers,
                protocol: Some(Protocol::Http2),
            }),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    )
    .expect("update flow");
    if !spec.res_body.is_empty() {
        let _ = sink.append_body_chunk(
            id,
            Direction::Response,
            spec.res_body.len() as u64,
            spec.res_body,
            65536,
            true,
        );
    }
    id
}

#[test]
fn tap_to_copy_url_headers_query_params_and_form_kv_breakdown() {
    let dir = UiTempDir::new("detail-kv-copy");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_flow(
        &sink,
        WriteFlowSpec {
            method: "POST",
            host: "api.vicanso.dev",
            path: "/v1/search?q=zniff%20mobile&env=prod",
            req_headers: vec![
                (
                    "content-type".into(),
                    "application/x-www-form-urlencoded".into(),
                ),
                ("x-request-id".into(), "trace-vicanso-99".into()),
            ],
            req_body: b"user=alice&token=secret%2B1",
            res_headers: vec![
                ("content-type".into(), "application/json".into()),
                ("x-edge-pop".into(), "hkg-01".into()),
            ],
            res_body: br#"{"result":{"total":3}}"#,
        },
    );

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert!(app.tree.has_text("Query Params · 2"));
    assert!(app.tree.has_text("zniff mobile"));
    assert!(app.tree.has_text("prod"));

    // Tap URL row copies URL + shows toast.
    assert!(app.tree.press_text(
        &mut app.core,
        "https://api.vicanso.dev/v1/search?q=zniff%20mobile&env=prod"
    ));
    assert_eq!(
        app.tree.last_clipboard(),
        Some("https://api.vicanso.dev/v1/search?q=zniff%20mobile&env=prod")
    );
    assert!(app.tree.has_text("Copied URL"));

    // Tap Query param row copies decoded value.
    assert!(app.tree.press_text(&mut app.core, "zniff mobile"));
    assert_eq!(app.tree.last_clipboard(), Some("zniff mobile"));
    assert!(app.tree.has_text("Copied q"));

    // Headers tab: tap header row copies header value.
    assert!(app.tree.press_text(&mut app.core, "Headers"));
    assert!(app.tree.press_text(&mut app.core, "trace-vicanso-99"));
    assert_eq!(app.tree.last_clipboard(), Some("trace-vicanso-99"));
    assert!(app.tree.has_text("Copied x-request-id"));

    // Body Request side: form KV breakdown renders, copies on tap, and toggles to Raw.
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert!(app.tree.has_text("Form Fields · 2"));
    assert!(app.tree.press_text(&mut app.core, "secret+1"));
    assert_eq!(app.tree.last_clipboard(), Some("secret+1"));
    assert!(app.tree.has_text("Copied token"));

    assert!(!app.snap().body_raw_mode);
    assert!(app.tree.press_test_id(&mut app.core, "body-raw-btn"));
    assert!(app.snap().body_raw_mode);
    assert!(app.tree.press_test_id(&mut app.core, "body-structured-btn"));
    assert!(!app.snap().body_raw_mode);

    // Zh localized headings, button copy, and accessible copy labels.
    app.run_on_state(|st| {
        st.set_language(Lang::Zh);
        st.set_detail_section(DetailSection::Overview);
    });
    assert!(app.tree.has_text("Query 参数 · 2"));
    assert!(app.tree.has_label("复制 URL"));
    assert!(app.tree.has_label("复制 q"));
    app.run_on_state(|st| st.set_detail_section(DetailSection::Body));
    assert!(app.tree.has_text("表单字段 · 2"));
    assert!(app.tree.has_text("复制正文"));
}

#[test]
fn image_preview_rejects_svg_and_json_raw_toggle_respects_a_to_b_transitions() {
    let dir = UiTempDir::new("detail-image-raw-a-to-b");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let id_json = write_flow(
        &sink,
        WriteFlowSpec {
            method: "GET",
            host: "api.vicanso.dev",
            path: "/v1/items",
            req_headers: Vec::new(),
            req_body: b"",
            res_headers: vec![("content-type".into(), "application/json".into())],
            res_body: br#"{"service":"vicanso","count":2}"#,
        },
    );
    let id_png = write_flow(
        &sink,
        WriteFlowSpec {
            method: "GET",
            host: "cdn.vicanso.dev",
            path: "/logo.png",
            req_headers: Vec::new(),
            req_body: b"",
            res_headers: vec![("content-type".into(), "image/png".into())],
            res_body: TINY_PNG,
        },
    );
    let id_svg = write_flow(
        &sink,
        WriteFlowSpec {
            method: "GET",
            host: "cdn.vicanso.dev",
            path: "/icon.svg",
            req_headers: Vec::new(),
            req_body: b"",
            res_headers: vec![("content-type".into(), "image/svg+xml".into())],
            res_body: br#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="4"/></svg>"#,
        },
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Select PNG flow -> Body shows Preview + mounted PNG image + PNG caption.
    app.run_on_state(move |st| st.select_flow(id_png, true));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(app.tree.has_text("Preview"));
    assert!(app.tree.has_text_containing("PNG · 1×1 · "));
    assert!(app.tree.has_image_uri_containing("data:image/png;nsh-key="));
    app.run_on_state(|st| {
        assert!(st.detail_derived.body_image_uri.with_untracked(|u| {
            u.as_deref()
                .is_some_and(|s| s.starts_with("data:image/png;base64,"))
        }));
    });

    // Select SVG flow -> SVG MUST NOT render an image preview.
    app.run_on_state(move |st| st.select_flow(id_svg, true));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(!app.tree.has_image_uri_containing("data:image/"));
    app.run_on_state(|st| {
        assert!(
            st.detail_derived
                .body_image_uri
                .with_untracked(Option::is_none)
        );
    });

    // Select JSON flow -> defaults to Tree (`body_raw_mode == false`), toggles to Raw, Copy Body works.
    app.run_on_state(move |st| st.select_flow(id_json, true));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(!app.snap().body_raw_mode);
    assert!(app.tree.has_text("Tree"));
    assert!(app.tree.press_test_id(&mut app.core, "body-raw-btn"));
    assert!(app.snap().body_raw_mode);

    assert!(app.tree.press_test_id(&mut app.core, "body-copy-btn"));
    assert!(app.tree.has_text("Copied body"));
    assert!(
        app.tree
            .last_clipboard()
            .is_some_and(|s| s.contains("\"service\": \"vicanso\""))
    );

    // A -> A' incremental ring refresh preserves `body_raw_mode == true`.
    sink.append_flow_updated(
        id_json,
        &RingFlowUpdate {
            comment: Some("refreshed".into()),
            ..Default::default()
        },
    )
    .expect("bump rev on flow");
    app.run_on_state(|st| st.apply_host_event(HostEvent::RingUpdated { epoch: 1, rev: 55 }));
    assert_eq!(app.snap().selected_id, Some(id_json));
    assert!(app.snap().body_raw_mode);

    // Switching body_side resets `body_raw_mode == false`.
    app.run_on_state(|st| st.set_body_side(0));
    assert!(!app.snap().body_raw_mode);

    // Re-enable Raw then switch A -> B flow -> resets `body_raw_mode == false`.
    app.run_on_state(|st| st.set_body_side(1));
    assert!(app.tree.press_test_id(&mut app.core, "body-raw-btn"));
    assert!(app.snap().body_raw_mode);
    app.run_on_state(move |st| st.select_flow(id_png, true));
    assert!(!app.snap().body_raw_mode);
}

#[test]
fn body_search_hit_count_stays_synced_with_tree_after_external_raw_resets() {
    let dir = UiTempDir::new("detail-search-tree-sync");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let id_a = write_flow(
        &sink,
        WriteFlowSpec {
            method: "POST",
            host: "api.vicanso.dev",
            path: "/v1/echo",
            req_headers: vec![("content-type".into(), "application/json".into())],
            req_body: br#"{"req":"vicanso","mode":"sync"}"#,
            res_headers: vec![("content-type".into(), "application/json".into())],
            res_body: br#"{"service":"vicanso","env":"prod"}"#,
        },
    );
    let id_b = write_flow(
        &sink,
        WriteFlowSpec {
            method: "GET",
            host: "edge.vicanso.dev",
            path: "/v1/ping",
            req_headers: Vec::new(),
            req_body: b"",
            res_headers: vec![("content-type".into(), "application/json".into())],
            res_body: br#"{"region":"hkg"}"#,
        },
    );

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert!(app.tree.press_text(&mut app.core, "Body"));
    assert!(!app.snap().body_raw_mode);

    // Search ":" -> 0 hits in JSON Tree mode vs 2 hits in Raw text lines.
    app.run_on_state(|st| st.body_search.set(":".to_string()));
    assert!(app.tree.has_text("0 ×"));

    assert!(app.tree.press_test_id(&mut app.core, "body-raw-btn"));
    assert!(app.snap().body_raw_mode);
    assert!(app.tree.has_text("2 ×"));

    // Reset 1: pressing Request while Body stays mounted resets raw mode & syncs tree_mode -> "0 ×".
    assert!(app.tree.press_text(&mut app.core, "Request"));
    assert!(!app.snap().body_raw_mode);
    assert!(app.tree.has_text("0 ×"));

    // Re-enter Raw on Response -> "2 ×", then Tablet A -> B select_flow resets raw mode & tree_mode -> "0 ×".
    assert!(app.tree.press_text(&mut app.core, "Response"));
    assert!(app.tree.press_test_id(&mut app.core, "body-raw-btn"));
    assert!(app.tree.has_text("2 ×"));
    app.run_on_state(move |st| st.select_flow(id_b, false));
    assert_eq!(app.snap().selected_id, Some(id_b));
    assert!(!app.snap().body_raw_mode);
    assert!(app.tree.press_text(&mut app.core, "Body"));
    app.run_on_state(|st| {
        assert!(st.body_tree_mode.get_untracked());
        st.body_search.set(":".to_string());
    });
    assert!(app.tree.has_text("0 ×"));
    let _ = id_a;
}
