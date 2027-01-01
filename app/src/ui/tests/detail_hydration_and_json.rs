use super::*;

#[test]
fn json_tree_builds_pointer_ids_root_only_expansion_search_cap_and_copy() {
    let raw = br#"{
        "statusCode": 400,
        "category": "validate",
        "extra": {
            "route": "/utils/v1/recognize",
            "a/b~c": true
        },
        "tags": ["alpha", null],
        "empty": {}
    }"#;
    let parsed = crate::present::parse_json_body(Some("application/json"), raw).expect("json");
    assert_eq!(parsed["statusCode"], 400);

    // GraphQL JSON & MessagePack also parse; form & truncated/non-JSON reject.
    let gql = br#"{"operationName":"GetUser","query":"query GetUser { id }","variables":{"id":1}}"#;
    assert!(crate::present::parse_json_body(Some("application/json"), gql).is_some());
    assert!(
        crate::present::parse_json_body(Some("application/x-msgpack"), b"\x82\xa2ok\xc3\xa1n\x07")
            .is_some()
    );
    assert!(
        crate::present::parse_json_body(Some("application/x-www-form-urlencoded"), b"a=1&b=2")
            .is_none()
    );
    assert!(
        crate::present::parse_json_body(Some("application/json"), br#"{"truncated":"#).is_none()
    );

    // Default unfiltered tree: expands only `$` one level; nested `extra` and `tags` start collapsed.
    let view = super::build_json_tree_view(&parsed, "");
    assert_eq!(view.auto_expand_ids, vec![SharedString::from("$")]);
    assert_eq!(view.items.len(), 1);
    assert_eq!(view.items[0].id.as_ref(), "$");
    assert_eq!(view.items[0].children.len(), 5);
    assert_eq!(
        super::visible_tree_row_count(&view.items, &view.auto_expand_ids),
        6,
        "root + 5 direct children visible; grandchildren under `extra` and `tags` remain collapsed"
    );

    // RFC 6901 pointer IDs & copy behavior (scalars unquoted, containers pretty JSON).
    assert!(view.meta.contains_key("$/extra/a~1b~0c"));
    assert_eq!(
        super::copy_json_node_value(&parsed, "$/category").as_deref(),
        Some("validate")
    );
    assert_eq!(
        super::copy_json_node_value(&parsed, "$/statusCode").as_deref(),
        Some("400")
    );
    assert_eq!(
        super::copy_json_node_value(&parsed, "$/tags/1").as_deref(),
        Some("null")
    );
    assert_eq!(
        super::copy_json_node_value(&parsed, "$/extra/a~1b~0c").as_deref(),
        Some("true")
    );
    let extra_copy = super::copy_json_node_value(&parsed, "$/extra").expect("extra object");
    assert!(extra_copy.contains("\"route\": \"/utils/v1/recognize\""));
    assert_eq!(super::copy_json_node_value(&parsed, "__truncated:$"), None);

    // Search filters to matching leaves & auto-expands ancestor paths down to matches.
    let jb = super::JsonBody {
        flow_id: 1,
        body_hash: 42,
        value: std::sync::Arc::new(parsed.clone()),
    };
    assert_eq!(super::json_tree_search_hits(&jb, "recognize"), 1);
    let searched = super::build_json_tree_view(&parsed, "recognize");
    assert!(searched.auto_expand_ids.contains(&SharedString::from("$")));
    assert!(
        searched
            .auto_expand_ids
            .contains(&SharedString::from("$/extra"))
    );
    assert_eq!(
        super::visible_tree_row_count(&searched.items, &searched.auto_expand_ids),
        3,
        "only `$` -> `extra` -> `route` should remain visible when searching `recognize`"
    );

    // Node budget cap prevents pathological huge JSON from stalling UI.
    let huge = serde_json::Value::Array((0..25).map(|i| serde_json::json!(i)).collect());
    let capped = super::build_json_tree_with_limit(&huge, "", 5);
    assert!(capped.items[0].children.len() <= 5);
    assert!(
        capped
            .meta
            .values()
            .any(|m| m.kind == super::JsonNodeKind::Truncated)
    );
}

#[tokio::test]
async fn json_tree_panel_mounts_inside_culled_detail_scroll_with_overflow() {
    use nsh_core::prelude::*;
    use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, NodeId, ViewKind};

    #[component]
    fn CulledJsonTreeHarness() -> impl IntoElement {
        provide_context(signal(Some(crate::i18n::Lang::En)));
        let open = signal(false);
        let search = signal(String::new());
        let obj: serde_json::Map<String, serde_json::Value> = (0..24)
            .map(|i| {
                (
                    format!("field_{i:02}"),
                    serde_json::json!(format!("val_{i}")),
                )
            })
            .collect();
        let json = signal(Some(super::JsonBody {
            flow_id: 7,
            body_hash: 99,
            value: std::sync::Arc::new(serde_json::Value::Object(obj)),
        }));
        view()
            .w(px(540.0))
            .h(px(600.0))
            .on_press(move || open.set(true))
            .child(
                scroll().flex_1().w_full().child(
                    super::uncull_nested_scroll(view())
                        .w_full()
                        .p_3()
                        .child(when(
                            move || open.get(),
                            move || super::json_tree_panel(json, search, |_| {}),
                        )),
                ),
            )
    }

    let mut core =
        super::tests_v05::init_core::<CulledJsonTreeHarness>(Size::new(px(540.0), px(600.0)));
    core.set_content_culling(true);

    let mut kinds = std::collections::HashMap::<NodeId, ViewKind>::new();
    let mut frames = std::collections::HashMap::<NodeId, Bounds<Points>>::new();
    let mut scroll_contents = std::collections::HashMap::<NodeId, Size<Points>>::new();
    let mut evs = Vec::new();
    let mut pump = |core: &mut Core<ApproxTextEngine>| {
        for _ in 0..12 {
            let batch = core.commit();
            if let Some(b) = &batch {
                for item in &b.items {
                    match item {
                        MountItem::Create { id, kind } => {
                            kinds.insert(*id, *kind);
                        }
                        MountItem::Frame { id, frame } => {
                            frames.insert(*id, *frame);
                        }
                        MountItem::ScrollContent { id, size } => {
                            scroll_contents.insert(*id, *size);
                        }
                        _ => {}
                    }
                }
            }
            evs.clear();
            core.take_events(&mut evs);
            let mut any = false;
            for ev in evs.drain(..) {
                if let nsh_core::element::JsEvent::Event(id, kind, payload) = ev {
                    any |= core.component_event(id, kind, &payload);
                }
            }
            if batch.is_none() && !any {
                break;
            }
        }
    };

    pump(&mut core);
    core.component_event(
        2,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    pump(&mut core);

    let tree_vscrolls = frames
        .iter()
        .filter(|(id, f)| {
            kinds.get(id) == Some(&ViewKind::Scroll)
                && f.size.height.0 > 0.0
                && scroll_contents
                    .get(id)
                    .is_some_and(|c| c.height.0 > f.size.height.0)
        })
        .count();
    assert!(
        tree_vscrolls >= 1,
        "expected json_tree_panel internal Scroll to mount and overflow when 25 rows are expanded"
    );
}

#[test]
fn web_poll_delay_and_long_poll_url_behave_cleanly() {
    use crate::ui::web_poll::{
        WEB_ACTIVE_FLOOR_MS, WEB_LONG_POLL_WAIT_MS, build_web_state_url, web_poll_delay_ms,
    };

    assert_eq!(build_web_state_url(false, None, false), "api/state");
    assert_eq!(build_web_state_url(true, None, false), "api/state?lite=1");
    assert_eq!(
        build_web_state_url(true, Some((3, 9)), true),
        "api/state?lite=1"
    );
    assert_eq!(
        build_web_state_url(true, Some((3, 9)), false),
        format!("api/state?lite=1&since_gen=3&since_rev=9&wait_ms={WEB_LONG_POLL_WAIT_MS}")
    );

    // State changes enforce the 400ms minimum floor; long-poll idle waits settle cleanly;
    // network errors back off 1s -> 2s -> 4s.
    assert_eq!(web_poll_delay_ms(true, true, true, 0), WEB_ACTIVE_FLOOR_MS);
    assert_eq!(web_poll_delay_ms(false, true, true, 5), WEB_ACTIVE_FLOOR_MS);
    assert_eq!(web_poll_delay_ms(true, false, true, 0), 500);
    assert_eq!(web_poll_delay_ms(false, false, true, 0), 1_500);
    assert_eq!(web_poll_delay_ms(true, false, false, 0), 1_000);
    assert_eq!(web_poll_delay_ms(true, false, false, 1), 1_000);
    assert_eq!(web_poll_delay_ms(true, false, false, 2), 2_000);
    assert_eq!(web_poll_delay_ms(true, false, false, 4), 4_000);
}

fn cached_view_fixture(
    id: u64,
    rev: u64,
    method: &str,
    path: &str,
    status: Option<u16>,
    body_meta: (bool, u64, u64),
) -> crate::session::CachedFlowView {
    let (finished, request_bytes, response_bytes) = body_meta;
    let t0 = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(10_000);
    crate::session::CachedFlowView {
        id,
        rev,
        protocol: Protocol::Http11,
        method: method.into(),
        host: "172.18.0.1:19876".into(),
        path: path.into(),
        url: format!("http://172.18.0.1:19876{path}"),
        client_ip: "127.0.0.1".into(),
        conn_info: crate::session::ConnInfo::default(),
        status,
        error: None,
        started: t0,
        response_at: finished.then_some(t0 + std::time::Duration::from_millis(5)),
        finished_at: finished.then_some(t0 + std::time::Duration::from_millis(7)),
        request_bytes,
        response_bytes,
        pinned: false,
        color: None,
        rule_hit: String::new(),
        rule_hits: Vec::new(),
        comment: String::new(),
        relay_source: None,
        grpc_status: None,
        is_grpc: false,
    }
}

fn cached_detail_fixture(
    id: u64,
    rev: u64,
    req_headers: Vec<(String, String)>,
    res_headers: Vec<(String, String)>,
    req_body: &[u8],
    res_body: &[u8],
) -> crate::session::CachedFlowDetail {
    crate::session::CachedFlowDetail {
        id,
        rev,
        request_headers: req_headers,
        response_headers: res_headers,
        response_trailers: Vec::new(),
        request_body: req_body.to_vec(),
        response_body: res_body.to_vec(),
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: None,
        response_encoding_error: None,
        request_expired: None,
        response_expired: None,
        messages: Vec::new(),
        messages_truncated: false,
    }
}

#[test]
fn web_cached_flow_detail_publishes_loading_then_hydrates_cleanly() {
    use nsh_core::element::{Runtime, create_root};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("zniff-ui-detail-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ca = Arc::new(crate::ca::Ca::open(&dir).unwrap());
    let hub = new_desktop_hub(ca).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let post_view = cached_view_fixture(1, 3, "POST", "/api/v1/orders", Some(201), (true, 38, 61));
    let inflight_v1 = cached_view_fixture(2, 10, "POST", "/upload", None, (false, 16, 0));
    let empty_view =
        cached_view_fixture(3, 1, "DELETE", "/api/v1/orders/1", Some(204), (true, 0, 0));
    hub.with_session(|session| {
        session.replace_cached_views(vec![post_view, inflight_v1, empty_view.clone()]);
    });

    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, ()) = create_root(move || {
        let shown = super::tests_v05::make_empty_shown();

        super::publish_detail(&shown, &hub, Some(1), Lang::En, None);
        assert!(shown.phase.get() == super::Phase::Ready);
        assert!(shown.req_headers_loading.get() && shown.res_headers_loading.get());
        assert!(shown.req_body_loading.get() && shown.res_body_loading.get());
        assert!(!shown.messages_loading.get() && !shown.diff_loading.get());

        hub.with_session(|s| {
            s.fill_cached_detail(cached_detail_fixture(
                1,
                3,
                vec![("Content-Type".into(), "application/json".into())],
                vec![("Content-Type".into(), "application/json".into())],
                br#"{"item":"book"}"#,
                br#"{"ok":true}"#,
            ));
        });
        super::publish_detail(&shown, &hub, Some(1), Lang::En, None);
        assert!(!shown.req_headers_loading.get() && !shown.res_headers_loading.get());
        assert!(!shown.req_body_loading.get() && !shown.res_body_loading.get());
        assert_eq!(
            (
                shown.request_headers.with(Vec::len),
                shown.response_headers.with(Vec::len)
            ),
            (1, 1)
        );
        assert!(
            shown.request_body.get().contains("\"item\"")
                && shown.response_body.get().contains("\"ok\"")
        );

        hub.with_session(|s| {
            s.fill_cached_detail(cached_detail_fixture(
                2,
                10,
                vec![("Host".into(), "172.18.0.1:19876".into())],
                Vec::new(),
                b"{\"part\":1}",
                &[],
            ));
        });
        super::publish_detail(&shown, &hub, Some(2), Lang::En, None);
        assert!(!shown.req_headers_loading.get() && !shown.req_body_loading.get());
        assert!(!shown.res_headers_loading.get() && !shown.res_body_loading.get());

        let inflight_v2 = cached_view_fixture(2, 12, "POST", "/upload", Some(201), (true, 16, 61));
        hub.with_session(|s| s.replace_cached_views(vec![inflight_v2, empty_view]));
        super::publish_detail(&shown, &hub, Some(2), Lang::En, None);
        assert!(!shown.req_headers_loading.get() && !shown.req_body_loading.get());
        assert!(shown.res_headers_loading.get() && shown.res_body_loading.get());

        super::publish_detail(&shown, &hub, Some(3), Lang::En, None);
        assert!(shown.req_headers_loading.get() && shown.res_headers_loading.get());
        assert!(!shown.req_body_loading.get() && !shown.res_body_loading.get());
        let rev_before = hub.with_session(|s| s.get(3).unwrap().rev);
        hub.with_session(|s| {
            s.fill_cached_detail(cached_detail_fixture(
                3,
                1,
                Vec::new(),
                Vec::new(),
                &[],
                &[],
            ));
        });
        assert!(hub.with_session(|s| s.get(3).unwrap().rev) > rev_before);
        super::publish_detail(&shown, &hub, Some(3), Lang::En, None);
        assert!(!shown.req_headers_loading.get() && !shown.res_headers_loading.get());
    });
    owner.dispose();
}

#[test]
fn next_paged_match_offset_finds_match_across_window_boundaries() {
    let cap = super::BODY_DISPLAY_CAP;
    let text = format!("{}needle-here", "a".repeat(cap + 50));
    let win = super::TextWindow {
        offset: 0,
        end: cap,
        total: text.len(),
    };
    let next = super::next_paged_match_offset(&text, win, "NEEDLE");
    assert_eq!(next, Some(cap));
}

#[tokio::test]
async fn doc_preview_chip_parses_html_lazily_on_click_and_memo_search_updates() {
    use super::tests_v05::{mount_reduced, provide_base_contexts};

    #[component]
    fn LazyDocAndSearchHarness() -> impl IntoElement {
        provide_base_contexts(crate::i18n::Lang::En);
        let controls = make_test_controls("lazy-doc-search");
        let shown = super::tests_v05::make_shown("https://api.vicanso.dev/doc", Some(200), "");
        shown.pane_width.set(560.0);
        shown.response_language.set("html".into());
        shown
            .response_body
            .set("<h1>Vicanso Heading</h1>\n<p>Body line</p>".into());
        shown.response_doc.set(None);
        shown.res_doc_preview.set(false);
        shown.response_doc_source.set(Some(super::DocSource {
            body_hash: 42,
            content_type: Some("text/html".into()),
            text: Arc::from("<h1>Vicanso Heading</h1><p>Body line</p>"),
        }));
        shown.messages.set(vec![
            super::HeaderLine {
                key: 1,
                name: "Server text".into(),
                value: "vicanso event".into(),
                hint: None,
            },
            super::HeaderLine {
                key: 2,
                name: "Client text".into(),
                value: "other payload".into(),
                hint: None,
            },
        ]);
        let selected = signal(Some(1_u64));
        let baseline = signal(None::<u64>);
        let folded = signal(0_u8);
        view()
            .w(px(600.0))
            .h(px(600.0))
            .flex_col()
            .child(super::body_section(
                "响应正文",
                "Response body",
                shown.response_body,
                shown.response_hex,
                shown.response_note,
                shown.response_language,
                shown.response_doc,
                signal(Vec::new()),
                shown.res_search,
                true,
                shown,
                controls.clone(),
                selected,
                baseline,
                folded,
                super::FOLD_RES_BODY,
                shown.res_body_loading,
            ))
            .child(super::messages_section(shown, controls, folded))
            .child(text(move || {
                format!(
                    "DOC:{} PREVIEW:{}",
                    shown.response_doc.with(Option::is_some),
                    shown.res_doc_preview.get()
                )
            }))
            .child(
                button()
                    .accessibility_label(Some(SharedString::from("SEARCH_MISS")))
                    .on_press(move || shown.res_search.set("missing_xyz_vicanso".into())),
            )
            .child(
                button()
                    .accessibility_label(Some(SharedString::from("FILTER_MSG")))
                    .on_press(move || shown.msg_search.set("vicanso".into())),
            )
    }

    let (mut core, mut tree) =
        mount_reduced::<LazyDocAndSearchHarness>(Size::new(px(600.0), px(600.0)));
    assert!(tree.has_text("DOC:false PREVIEW:false"));
    assert!(tree.has_text("Preview"));
    assert!(tree.has_text("2"));

    // Clicking Preview triggers lazy parse of HTML Document.
    assert!(tree.press_text(&mut core, "Preview"));
    assert!(tree.has_text("DOC:true PREVIEW:true"));

    // Toggle Preview back off to test code search memo empty state.
    assert!(tree.press_text(&mut core, "Preview"));
    assert!(tree.has_text("DOC:true PREVIEW:false"));
    assert!(tree.press_label(&mut core, "SEARCH_MISS"));
    assert!(tree.has_text("No matching lines in body"));

    // Filtered message memo updates count badge cleanly.
    assert!(tree.press_label(&mut core, "FILTER_MSG"));
    assert!(tree.has_text("1/2"));
}
