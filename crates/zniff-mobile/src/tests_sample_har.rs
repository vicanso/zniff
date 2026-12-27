use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_core::sample_har::{SAMPLE_FLOW_COUNT, sample_har_document, sample_har_flows};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::host_bridge::HostEvent;
use crate::session_store::MobileSessionStore;
use crate::state::MobileTab;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

#[test]
fn session_store_import_flows_and_har_json_survive_poll_and_clear_cleanly() {
    let dir = UiTempDir::new("session-store-import");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg.clone()).expect("open ring");
    let real_id = write_sample_ring_flow(&sink, "real.vicanso.dev", "/v1/live", 200, b"", b"ok");

    let mut store = MobileSessionStore::open(&ring_cfg.dir);
    assert_eq!(store.total_flow_count(), 1);

    let imported = store.import_flows(sample_har_flows());
    assert_eq!(imported, SAMPLE_FLOW_COUNT);
    assert_eq!(store.total_flow_count(), 1 + SAMPLE_FLOW_COUNT);

    let rows = store.matching_rows("");
    assert_eq!(rows.len(), 1 + SAMPLE_FLOW_COUNT);
    let ai_row = rows
        .iter()
        .find(|r| r.host == "ai.vicanso.dev")
        .expect("ai SSE row");
    assert!(ai_row.has_llm);
    assert!(ai_row.id >= (1_u64 << 62));

    // Detail, meta detail, cURL, pin, HAR export, facets, and filter catalog all work on imported IDs.
    let detail = store.flow_detail(ai_row.id).expect("hydrated sample flow");
    assert_eq!(detail.id, ai_row.id);
    assert!(store.flow_meta_detail(ai_row.id).is_some());
    assert!(
        store
            .curl_command(ai_row.id)
            .expect("curl")
            .contains("ai.vicanso.dev")
    );
    assert!(store.toggle_pin(ai_row.id));
    assert!(
        store
            .matching_rows("pin:")
            .iter()
            .any(|r| r.id == ai_row.id)
    );
    assert!(
        store
            .export_har("host:ai.vicanso.dev")
            .contains("ai.vicanso.dev")
    );
    assert!(
        store
            .facets("")
            .domains
            .iter()
            .any(|d| d.label == "pinned.vicanso.dev")
    );
    assert!(
        store
            .filter_catalog()
            .hosts
            .iter()
            .any(|h| h == "auth.vicanso.dev")
    );

    // Poll without epoch reset keeps synthetic imported flows intact alongside new real ring entries.
    let real_id_2 = write_sample_ring_flow(&sink, "poll.vicanso.dev", "/v2", 200, b"", b"ok2");
    let poll = store.poll();
    assert!(!poll.epoch_reset);
    assert_eq!(store.total_flow_count(), 2 + SAMPLE_FLOW_COUNT);
    assert!(store.flow_meta_detail(real_id).is_some());
    assert!(store.flow_meta_detail(real_id_2).is_some());
    assert!(store.flow_meta_detail(ai_row.id).is_some());

    // Clear resets all real + synthetic flows without letting synthetic IDs raise cleared_floor.
    store.clear();
    assert_eq!(store.total_flow_count(), 0);
    let real_id_3 =
        write_sample_ring_flow(&sink, "after-clear.vicanso.dev", "/v3", 200, b"", b"ok3");
    store.poll();
    assert_eq!(store.total_flow_count(), 1);
    assert_eq!(store.matching_rows("")[0].id, real_id_3);

    // HAR JSON import validates schema and imports entries cleanly.
    assert!(store.import_har_json("not-json").is_err());
    assert!(store.import_har_json(r#"{"foo":1}"#).is_err());
    let har_str = serde_json::to_string(&sample_har_document()).expect("serialize har");
    assert_eq!(
        store.import_har_json(&har_str).expect("import har"),
        SAMPLE_FLOW_COUNT
    );
    assert_eq!(store.total_flow_count(), 1 + SAMPLE_FLOW_COUNT);
}

#[test]
fn capture_empty_state_and_menu_load_sample_session_with_llm_and_errors() {
    let dir = UiTempDir::new("ui-load-sample");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    assert_eq!(app.snap().flows_len, 0);
    assert!(app.tree.has_text("Load Sample Session"));
    let btn_h = app
        .tree
        .frame_height_for_text_parent("Load Sample Session")
        .expect("Load Sample Session button frame");
    assert!(btn_h >= 28.0);
    let eff_h = app
        .tree
        .effective_size_for_text_parent("Load Sample Session")
        .expect("Load Sample Session hitbox")
        .height
        .0;
    assert!(eff_h >= TOUCH_TARGET_MIN_PT);

    // Tap Secondary CTA in empty state -> loads 7 *.vicanso.dev flows & shows toast.
    assert!(app.tree.press_test_id(&mut app.core, "capture-load-sample"));
    assert_eq!(app.snap().flows_len, SAMPLE_FLOW_COUNT);
    assert!(app.tree.has_text("Loaded 7 sample flows"));
    assert!(app.tree.has_text("app.vicanso.dev"));
    assert!(app.tree.has_text("ai.vicanso.dev"));
    assert!(app.tree.has_text("pinned.vicanso.dev"));

    // Selecting the LLM sample row activates the LLM inspector tab.
    assert!(app.tree.press_text(&mut app.core, "ai.vicanso.dev"));
    assert_eq!(app.snap().routes_len, 2);
    assert!(app.tree.has_text("LLM"));
    assert!(app.tree.press_text(&mut app.core, "LLM"));
    assert!(app.tree.has_text("gpt-4o-mini"));
    app.run_on_state(|st| st.pop_detail_route());
    assert_eq!(app.snap().routes_len, 1);

    // Header overflow menu also exposes Load Sample Session.
    assert!(
        app.tree
            .choose_menu_button_item(&mut app.core, "capture-more", "Load Sample Session")
    );
    assert_eq!(app.snap().flows_len, SAMPLE_FLOW_COUNT * 2);
}

#[test]
fn external_har_import_switches_tab_clears_stale_filter_pops_detail_and_guards_errors() {
    let dir = UiTempDir::new("ui-external-har");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    let old_id = write_sample_ring_flow(&sink, "stale.vicanso.dev", "/old", 200, b"", b"old");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Dirty state: push detail route, apply a non-matching filter, then switch to Settings tab.
    app.run_on_state(move |st| {
        st.select_flow(old_id, true);
        st.filter_draft.set("host:missing.vicanso.dev".to_string());
        st.apply_filter_draft();
        st.switch_tab(MobileTab::Settings);
    });
    assert_eq!(app.snap().active_tab, MobileTab::Settings);
    assert_eq!(app.snap().routes_len, 2);
    assert_eq!(app.snap().flows_len, 0);

    // Deliver external HAR via HostEvent::HarImported with a distinct host.
    let mut doc = sample_har_document();
    doc["log"]["entries"][0]["request"]["url"] = serde_json::json!("https://imported.vicanso.dev/");
    let har_json = serde_json::to_string(&doc).expect("serialize har");
    app.run_on_state(move |st| {
        st.apply_host_event(HostEvent::HarImported {
            filename: "trace-session.har".into(),
            har_json,
        });
    });

    assert_eq!(app.snap().active_tab, MobileTab::Capture);
    assert_eq!(app.snap().routes_len, 1);
    assert_eq!(app.snap().flows_len, 1 + SAMPLE_FLOW_COUNT);
    assert!(app.tree.has_text("imported.vicanso.dev"));
    assert!(app.tree.has_text("Imported 7 flows (trace-session.har)"));
    app.run_on_state(|st| {
        assert!(st.filter.with_untracked(String::is_empty));
        assert!(st.filter_draft.with_untracked(String::is_empty));
        assert!(
            st.facets
                .with_untracked(|f| f.domains.iter().any(|d| d.label == "imported.vicanso.dev"))
        );
        assert!(
            st.filter_catalog
                .with_untracked(|c| c.hosts.iter().any(|h| h == "imported.vicanso.dev"))
        );
    });

    // Invalid HAR JSON shows localized error toast without wiping existing flows.
    let base = nsh_core::time::now();
    app.run_on_state(|st| {
        st.set_language(Lang::Zh);
        st.apply_host_event(HostEvent::HarImported {
            filename: "broken.har".into(),
            har_json: "{not-json".into(),
        });
    });
    assert!(app.tree.has_text_containing("导入 HAR 失败："));
    assert_eq!(app.snap().flows_len, 1 + SAMPLE_FLOW_COUNT);

    // Empty HAR entries array shows clear notice without altering flows.
    app.run_on_state(move |st| {
        st.advance_timers_at(base + Duration::from_millis(5_500));
        st.apply_host_event(HostEvent::HarImported {
            filename: "empty.har".into(),
            har_json: r#"{"log":{"version":"1.2","entries":[]}}"#.into(),
        });
    });
    assert!(app.tree.has_text("HAR 文件中未包含可导入的请求"));
    assert_eq!(app.snap().flows_len, 1 + SAMPLE_FLOW_COUNT);
}
