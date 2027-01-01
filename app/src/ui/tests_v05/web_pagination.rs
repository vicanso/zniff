//! Unit and headless UI tests for web cursor pagination state retention, reset transitions,
//! and the bilingual "Load older flows" bar.

use super::*;
use std::cell::{Cell, RefCell};

fn cached_view(id: u64, rev: u64, host: &str, status: Option<u16>) -> session::CachedFlowView {
    let t0 = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(id * 10);
    session::CachedFlowView {
        id,
        rev,
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: host.into(),
        path: format!("/v1/{id}"),
        url: format!("https://{host}/v1/{id}"),
        client_ip: "127.0.0.1".into(),
        conn_info: session::ConnInfo::default(),
        status,
        error: None,
        started: t0,
        response_at: None,
        finished_at: None,
        request_bytes: 0,
        response_bytes: 0,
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

fn page_meta(
    total_matching: usize,
    session_total: Option<usize>,
    session_epoch: Option<u64>,
    has_more_older: bool,
    oldest_id: Option<u64>,
) -> WebPageMeta {
    WebPageMeta {
        total_matching,
        session_total,
        session_epoch,
        has_more_older,
        oldest_id,
    }
}

#[test]
fn web_pagination_merges_older_pages_and_retains_them_across_live_tail_updates() {
    assert_eq!(
        WebFlowsPagination::build_flows_url("", None, None),
        "api/flows"
    );
    assert_eq!(
        WebFlowsPagination::build_flows_url("host:api.vicanso.dev", Some(151), Some(2000)),
        "api/flows?filter=host%3Aapi.vicanso.dev&before_id=151&limit=2000"
    );

    let mut session = session::Session::default();
    let mut pag = WebFlowsPagination::default();

    let tail1: Vec<_> = (16..=25)
        .map(|id| cached_view(id, 1, "api.vicanso.dev", Some(200)))
        .collect();
    pag.apply_tail_page(
        &mut session,
        "",
        tail1,
        page_meta(25, Some(25), Some(1), true, Some(16)),
    );
    assert!(pag.has_more_older);
    assert_eq!(pag.oldest_id, Some(16));
    assert_eq!(pag.loaded_count, 10);

    assert_eq!(
        pag.begin_loading_older(),
        Some((16, String::new(), Some(1)))
    );
    assert!(pag.loading_older);

    let older1: Vec<_> = (6..=15)
        .map(|id| cached_view(id, 1, "api.vicanso.dev", Some(200)))
        .collect();
    assert!(pag.apply_older_page(
        &mut session,
        "",
        Some(1),
        older1,
        page_meta(25, Some(25), Some(1), true, Some(6)),
    ));
    assert!(!pag.loading_older);
    assert!(pag.has_more_older);
    assert_eq!(pag.oldest_id, Some(6));
    assert_eq!(pag.loaded_count, 20);

    session.fill_cached_detail(session::CachedFlowDetail {
        id: 12,
        rev: 1,
        request_headers: vec![("Host".into(), "api.vicanso.dev".into())],
        response_headers: Vec::new(),
        response_trailers: Vec::new(),
        request_body: b"kept-12".to_vec(),
        response_body: Vec::new(),
        request_truncated: false,
        response_truncated: false,
        request_encoding_error: None,
        response_encoding_error: None,
        request_expired: None,
        response_expired: None,
        messages: Vec::new(),
        messages_truncated: false,
    });

    // Live tail update retains 6..=17 + hydrated detail #12 while updating 18 and adding 26..=27.
    let tail2: Vec<_> = (18..=27)
        .map(|id| {
            let (rev, st) = if id == 18 {
                (2, Some(201))
            } else {
                (1, Some(200))
            };
            cached_view(id, rev, "api.vicanso.dev", st)
        })
        .collect();
    pag.apply_tail_page(
        &mut session,
        "",
        tail2,
        page_meta(27, Some(27), Some(1), true, Some(18)),
    );
    assert_eq!(
        session.iter().map(|f| f.id).collect::<Vec<_>>(),
        (6..=27).collect::<Vec<_>>()
    );
    assert_eq!(session.get(18).and_then(|f| f.status), Some(201));
    assert_eq!(session.get(12).unwrap().request_body, b"kept-12");
    assert_eq!(pag.oldest_id, Some(6));
    assert!(pag.has_more_older);
    assert_eq!(pag.loaded_count, 22);
    assert_eq!(
        pag.snapshot(),
        WebPaginationSnapshot {
            has_more_older: true,
            oldest_id: Some(6),
            total_matching: 27,
            loaded_count: 22,
            loading_older: false,
        }
    );
}

#[test]
fn web_pagination_resets_on_filter_change_clear_and_server_epoch() {
    let mut session = session::Session::default();
    let mut pag = WebFlowsPagination::default();
    let seed_tail = |s: &mut session::Session, p: &mut WebFlowsPagination, epoch| {
        p.apply_tail_page(
            s,
            "",
            (16..=25)
                .map(|id| cached_view(id, 1, "api.vicanso.dev", Some(200)))
                .collect(),
            page_meta(25, Some(25), Some(epoch), true, Some(16)),
        );
        assert!(
            p.apply_older_page(
                s,
                "",
                Some(epoch),
                (6..=15)
                    .map(|id| cached_view(id, 1, "api.vicanso.dev", Some(200)))
                    .collect(),
                page_meta(25, Some(25), Some(epoch), true, Some(6)),
            )
        );
    };

    seed_tail(&mut session, &mut pag, 1);
    assert!(pag.begin_loading_older().is_some());

    // Filter change (`A -> B`) wipes accumulated older pages and rejects stale older-page responses.
    pag.apply_tail_page(
        &mut session,
        "host:auth.vicanso.dev",
        vec![cached_view(20, 1, "auth.vicanso.dev", Some(200))],
        page_meta(1, Some(25), Some(1), false, Some(20)),
    );
    assert!(!pag.has_more_older);
    assert!(!pag.loading_older);
    assert_eq!(pag.loaded_count, 1);
    assert!(!pag.apply_older_page(
        &mut session,
        "",
        Some(1),
        vec![cached_view(1, 1, "api.vicanso.dev", Some(200))],
        page_meta(25, Some(25), Some(1), false, Some(1)),
    ));

    // Re-seed then observe new server epoch -> resets cursor and loaded older pages cleanly.
    seed_tail(&mut session, &mut pag, 1);
    assert_eq!(pag.loaded_count, 20);
    pag.observe_server_epoch(2);
    assert!(!pag.has_more_older);
    assert_eq!(pag.loaded_count, 0);
}

#[component]
fn WebOlderBannerHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let clicks = signal(0_usize);
    let holder: Rc<RefCell<Option<WebPaginationSignals>>> = Rc::new(RefCell::new(None));
    let cb_holder = Rc::clone(&holder);
    let sigs = WebPaginationSignals::new(Rc::new(move || {
        clicks.update(|c| *c += 1);
        if let Some(s) = cb_holder.borrow().as_ref() {
            s.loading_older.set(true);
        }
    }));
    *holder.borrow_mut() = Some(sigs.clone());
    provide_context(sigs.clone());

    let (s_seed, s_done, s_reset) = (sigs.clone(), sigs.clone(), sigs.clone());
    view()
        .w(px(640.0))
        .h(px(160.0))
        .flex_col()
        .child(
            button()
                .accessibility_label(Some(SharedString::from("SEED_MORE")))
                .on_press(move || {
                    s_seed.sync_from(WebPaginationSnapshot {
                        has_more_older: true,
                        oldest_id: Some(151),
                        total_matching: 2150,
                        loaded_count: 2000,
                        loading_older: false,
                    });
                }),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("FINISH_LOAD")))
                .on_press(move || {
                    s_done.sync_from(WebPaginationSnapshot {
                        has_more_older: false,
                        oldest_id: Some(1),
                        total_matching: 2150,
                        loaded_count: 2150,
                        loading_older: false,
                    });
                }),
        )
        .child(
            button()
                .accessibility_label(Some(SharedString::from("RESET_FILTER")))
                .on_press(move || {
                    s_reset.sync_from(WebPaginationSnapshot::default());
                }),
        )
        .child(text(move || {
            format!(
                "CLICKS={}|LOADING={}|HAS_MORE={}",
                clicks.get(),
                sigs.loading_older.get(),
                sigs.has_more_older.get(),
            )
        }))
        .child(web_older_flows_banner())
}

#[tokio::test]
async fn web_older_flows_banner_renders_bilingual_counts_loading_state_and_resets_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<WebOlderBannerHarness>(Size::new(px(640.0), px(160.0)));

        let (btn_lbl, loading_lbl, count_text) = match lang {
            Lang::Zh => (
                "加载更早流量",
                "正在加载…",
                "已加载 2,000 / 2,150 条匹配流量",
            ),
            Lang::En => (
                "Load older flows",
                "Loading…",
                "Loaded 2,000 of 2,150 matching flows",
            ),
        };
        assert!(!tree.has_text(btn_lbl));

        assert!(tree.press_label(&mut core, "SEED_MORE"));
        assert!(tree.has_text(btn_lbl));
        assert!(tree.has_text(count_text));

        assert!(tree.press_label(&mut core, btn_lbl));
        assert!(tree.has_text("CLICKS=1|LOADING=true|HAS_MORE=true"));
        assert!(tree.has_text(loading_lbl));
        let _ = tree.press_label(&mut core, btn_lbl);
        assert!(tree.has_text("CLICKS=1|LOADING=true|HAS_MORE=true"));

        assert!(tree.press_label(&mut core, "FINISH_LOAD"));
        assert!(!tree.has_text(btn_lbl));
        assert!(!tree.has_text(loading_lbl));

        assert!(tree.press_label(&mut core, "SEED_MORE"));
        assert!(tree.has_text(btn_lbl));
        assert!(tree.press_label(&mut core, "RESET_FILTER"));
        assert!(!tree.has_text(btn_lbl));
    }
}
