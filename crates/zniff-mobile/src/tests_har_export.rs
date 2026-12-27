use std::time::SystemTime;

use nsh_core::prelude::*;
use serde_json::Value;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{
    RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink, RingResponseHead,
};
use zniff_core::session::{Direction, FlowDraft, Protocol};

use crate::host_bridge::{HostCommand, ShareExportHarPayload};
use crate::mobile_prefs::load_mobile_prefs;
use crate::session_store::MobileSessionStore;
use crate::state::MobileTab;
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

fn write_credential_flow(
    sink: &RingLogSink,
    host: &str,
    path: &str,
    bearer: &str,
    cookie_val: &str,
    set_cookie_val: &str,
) -> u64 {
    let url = format!("https://{host}{path}");
    let id = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: "POST".to_string(),
                    host: host.to_string(),
                    path: path.to_string(),
                    url,
                    request_headers: vec![
                        ("authorization".into(), format!("Bearer {bearer}")),
                        ("cookie".into(), format!("sid={cookie_val}")),
                        ("content-type".into(), "application/json".into()),
                    ],
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create flow");
    let req_body = format!(r#"{{"token":"{bearer}-json"}}"#);
    let _ = sink.append_body_chunk(
        id,
        Direction::Request,
        req_body.len() as u64,
        req_body.as_bytes(),
        65536,
        true,
    );
    sink.append_flow_updated(
        id,
        &RingFlowUpdate {
            response: Some(RingResponseHead {
                status: 200,
                response_at: SystemTime::now(),
                headers: vec![
                    (
                        "set-cookie".into(),
                        format!("refresh={set_cookie_val}; HttpOnly; Secure"),
                    ),
                    ("content-type".into(), "application/json".into()),
                ],
                protocol: Some(Protocol::Http2),
            }),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    )
    .expect("update flow");
    id
}

fn take_last_har_payload(mock: &crate::host_bridge::MockHostBridge) -> ShareExportHarPayload {
    mock.take_commands()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            HostCommand::ShareExportHar(p) => Some(p),
            _ => None,
        })
        .expect("ShareExportHar command")
}

#[test]
fn single_flow_har_export_scopes_to_detail_flow_and_toggles_redaction() {
    let dir = UiTempDir::new("single-har-export");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let id_a = write_credential_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/orders",
        "secret-alpha-tok",
        "alpha-cookie",
        "alpha-refresh",
    );
    write_credential_flow(
        &sink,
        "auth.vicanso.dev",
        "/v1/login",
        "secret-beta-tok",
        "beta-cookie",
        "beta-refresh",
    );

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Push detail for Flow A only.
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().routes_len, 2);

    // Detail overflow menu -> Export Flow HAR (Redacted).
    let _ = app.mock.take_commands();
    assert!(app.tree.choose_menu_button_item(
        &mut app.core,
        "detail-more",
        "Export Flow HAR (Redacted)"
    ));
    let redacted_payload = take_last_har_payload(&app.mock);
    assert_eq!(redacted_payload.filename, format!("zniff-flow-{id_a}.har"));
    assert!(app.tree.has_text("Ready to export flow HAR (redacted)"));
    assert!(!redacted_payload.har_json.contains("auth.vicanso.dev"));
    assert!(!redacted_payload.har_json.contains("secret-alpha-tok"));
    assert!(!redacted_payload.har_json.contains("alpha-cookie"));
    assert!(!redacted_payload.har_json.contains("alpha-refresh"));
    assert!(!redacted_payload.har_json.contains("secret-beta-tok"));

    let doc: Value = serde_json::from_str(&redacted_payload.har_json).expect("valid HAR JSON");
    assert_eq!(doc["log"]["_redacted"], Value::Bool(true));
    let entries = doc["log"]["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["request"]["url"],
        "https://api.vicanso.dev/v1/orders"
    );
    let req_hdrs = entries[0]["request"]["headers"].as_array().unwrap();
    assert!(
        req_hdrs
            .iter()
            .any(|h| h["name"] == "authorization" && h["value"] == "Bearer [REDACTED]")
    );
    assert!(
        req_hdrs
            .iter()
            .any(|h| h["name"] == "cookie" && h["value"] == "sid=[REDACTED]")
    );
    let res_hdrs = entries[0]["response"]["headers"].as_array().unwrap();
    assert!(res_hdrs.iter().any(|h| {
        h["name"] == "set-cookie"
            && h["value"]
                .as_str()
                .is_some_and(|v| v.contains("refresh=[REDACTED]") && !v.contains("alpha-refresh"))
    }));

    // Detail overflow menu -> Export Flow HAR (Raw).
    let _ = app.mock.take_commands();
    assert!(app.tree.choose_menu_button_item(
        &mut app.core,
        "detail-more",
        "Export Flow HAR (Raw)"
    ));
    let raw_payload = take_last_har_payload(&app.mock);
    assert_eq!(raw_payload.filename, format!("zniff-flow-{id_a}.har"));
    assert!(app.tree.has_text("Ready to export flow HAR (raw)"));
    assert!(!raw_payload.har_json.contains("auth.vicanso.dev"));
    assert!(raw_payload.har_json.contains("Bearer secret-alpha-tok"));
    assert!(raw_payload.har_json.contains("sid=alpha-cookie"));
    assert!(raw_payload.har_json.contains("refresh=alpha-refresh"));

    let raw_doc: Value = serde_json::from_str(&raw_payload.har_json).expect("valid raw HAR");
    assert!(raw_doc["log"].get("_redacted").is_none());
    assert_eq!(raw_doc["log"]["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn settings_redact_export_persists_and_session_exports_respect_filter_and_empty_guard() {
    let dir = UiTempDir::new("session-har-redact");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    write_credential_flow(
        &sink,
        "api.vicanso.dev",
        "/v1/account",
        "top-secret-vicanso",
        "c-secret",
        "r-secret",
    );
    write_sample_ring_flow(&sink, "cdn.vicanso.dev", "/app.js", 200, b"", b"ok");

    let mut store = MobileSessionStore::open(dir.0.join("ring"));
    let marker_id = store.insert_marker("Stage marker".to_string());
    assert!(
        store
            .export_single_har_with_redact(marker_id, true)
            .is_none()
    );
    let (all_count, all_redacted) = store.export_har_with_redact("", true);
    assert_eq!(all_count, 2);
    assert!(!all_redacted.contains("top-secret-vicanso"));

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    assert!(app.snap().redact_export);

    // Insert marker in live UI too to confirm marker rows never inflate export count or bypass empty guard.
    app.run_on_state(|st| {
        let _ = st.insert_session_marker(Some("Before export"));
        st.filter.set("host:missing.vicanso.dev".to_string());
        st.refresh_rows_from_store();
    });

    // Empty-export guard skips ShareExportHar when 0 flows match.
    let _ = app.mock.take_commands();
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.has_text("Redact Secrets on Export"));
    assert!(app.tree.press_text(&mut app.core, "Export HAR"));
    assert!(app.mock.take_commands().is_empty());
    assert!(app.tree.has_text("No matching flows to export"));

    // Apply `host:api.vicanso.dev` -> Capture menu Redacted & Raw exports scope strictly to 1 matching flow.
    app.run_on_state(|st| {
        st.switch_tab(MobileTab::Capture);
        st.filter_only_host("api.vicanso.dev");
    });

    let _ = app.mock.take_commands();
    assert!(app.tree.choose_menu_button_item(
        &mut app.core,
        "capture-more",
        "Export HAR (Redacted)"
    ));
    let cap_red = take_last_har_payload(&app.mock);
    assert!(app.tree.has_text("Ready to export 1 flow (redacted)"));
    assert!(cap_red.har_json.contains("api.vicanso.dev"));
    assert!(!cap_red.har_json.contains("cdn.vicanso.dev"));
    assert!(!cap_red.har_json.contains("top-secret-vicanso"));

    let _ = app.mock.take_commands();
    assert!(
        app.tree
            .choose_menu_button_item(&mut app.core, "capture-more", "Export Raw HAR")
    );
    let cap_raw = take_last_har_payload(&app.mock);
    assert!(app.tree.has_text("Ready to export 1 flow (raw)"));
    assert!(cap_raw.har_json.contains("top-secret-vicanso"));
    assert!(!cap_raw.har_json.contains("cdn.vicanso.dev"));

    // Toggle Settings -> Redact Secrets on Export OFF -> Settings Export HAR outputs raw & persists!
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "settings-redact-export")
    );
    assert!(!app.snap().redact_export);
    assert!(!load_mobile_prefs(&dir.0.join("ca")).redact_export);

    let _ = app.mock.take_commands();
    assert!(app.tree.press_text(&mut app.core, "Export HAR"));
    let settings_raw = take_last_har_payload(&app.mock);
    assert!(settings_raw.har_json.contains("Bearer top-secret-vicanso"));
    assert!(!settings_raw.har_json.contains("cdn.vicanso.dev"));

    // Cold relaunch restores redact_export = false.
    drop(app);
    let mut restored = MountedMobile::mount_restored(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );
    assert!(!restored.snap().redact_export);

    // Zh locale verification for Settings row, Capture menu, Detail menu, and export count toast.
    restored.run_on_state(|st| {
        st.set_language(Lang::Zh);
        st.switch_tab(MobileTab::Settings);
    });
    assert!(restored.tree.has_text("导出时自动脱敏凭证"));
    assert!(
        restored
            .tree
            .has_text("自动遮罩 Cookie、Authorization 与常见 Token")
    );

    restored.run_on_state(|st| {
        st.switch_tab(MobileTab::Capture);
        st.clear_filter_and_close_sheet();
    });
    let _ = restored.mock.take_commands();
    assert!(restored.tree.choose_menu_button_item(
        &mut restored.core,
        "capture-more",
        "导出会话 HAR（脱敏）"
    ));
    assert!(restored.tree.has_text("已准备导出 2 条请求（已脱敏）"));

    assert!(
        restored
            .tree
            .press_text(&mut restored.core, "api.vicanso.dev")
    );
    assert!(restored.tree.choose_menu_button_item(
        &mut restored.core,
        "detail-more",
        "导出此请求 HAR（脱敏）"
    ));
    assert!(restored.tree.has_text("已准备导出当前请求 HAR（已脱敏）"));
}
