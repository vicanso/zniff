use std::time::Duration;

use nsh_core::platform::Os;
use nsh_core::prelude::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingLogConfig, RingLogSink};
use zniff_ui::kit::TOUCH_TARGET_MIN_PT;

use crate::replay::{
    ReplayDraft, ReplayOutcome, execute_mobile_replay, should_use_nsh_fetch_for_os,
};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env};

#[test]
fn replay_routing_policy_unifies_mobile_schemes_and_preserves_desktop_loopback() {
    for os in [Os::Ios, Os::Android] {
        assert!(should_use_nsh_fetch_for_os(os, "http://api.vicanso.dev/v1"));
        assert!(should_use_nsh_fetch_for_os(
            os,
            "https://api.vicanso.dev/v1"
        ));
        assert!(should_use_nsh_fetch_for_os(
            os,
            "  HTTP://api.vicanso.dev/health"
        ));
    }
    for os in [Os::MacOs, Os::Linux, Os::Windows] {
        assert!(!should_use_nsh_fetch_for_os(
            os,
            "http://api.vicanso.dev/v1"
        ));
        assert!(!should_use_nsh_fetch_for_os(
            os,
            "  HTTP://127.0.0.1:8877/ok"
        ));
        assert!(should_use_nsh_fetch_for_os(
            os,
            "https://api.vicanso.dev/v1"
        ));
    }

    let json_outcome = ReplayOutcome {
        status: 200,
        status_text: "OK".to_string(),
        elapsed_ms: 18,
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        body: br#"{"service":"vicanso.dev","ok":true}"#.to_vec(),
    };
    let formatted = json_outcome.formatted_body();
    assert!(formatted.contains("\"service\": \"vicanso.dev\""));
    assert!(formatted.contains("\"ok\": true"));

    let bin_outcome = ReplayOutcome {
        status: 200,
        status_text: "OK".to_string(),
        elapsed_ms: 5,
        headers: vec![(
            "content-type".to_string(),
            "application/octet-stream".to_string(),
        )],
        body: vec![0xff, 0x00, 0xab, 0xcd],
    };
    assert!(bin_outcome.formatted_body().contains("ff 00 ab cd"));
}

#[tokio::test]
async fn execute_mobile_replay_handles_loopback_http_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("addr");

    let srv = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0_u8; 1024];
            let _ = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut buf)).await;
            let body = br#"{"host":"api.vicanso.dev","replayed":true}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Host: api.vicanso.dev\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.write_all(body).await;
        }
    });

    let draft = ReplayDraft {
        source_flow_id: Some(1),
        method: "GET".to_string(),
        url: format!("http://{addr}/v1/ping"),
        headers_text: "X-From: mobile".to_string(),
        body_text: String::new(),
    };
    let outcome = execute_mobile_replay(&draft)
        .await
        .expect("loopback http replay via unified entrypoint");
    assert_eq!(outcome.status, 200);
    assert!(outcome.formatted_body().contains("\"replayed\": true"));
    let _ = srv.await;
}

#[test]
fn replay_modal_capture_footnote_structured_inspector_and_a_to_b_reset() {
    let dir = UiTempDir::new("replay-inspector");
    let sink = RingLogSink::open(RingLogConfig::new(dir.0.join("ring"))).expect("open ring");
    let id_a = write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/orders", 200, b"", b"ok");
    let id_b = write_sample_ring_flow(&sink, "auth.vicanso.dev", "/oauth/token", 200, b"", b"ok");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // 1) Open Replay with capture OFF -> shows direct-to-origin footnote; toggling capture flips copy cleanly.
    app.run_on_state(move |st| st.open_replay_for_flow(id_a));
    assert!(app.snap().replay_open);
    assert!(
        app.tree
            .has_text("Capture off: request will be sent directly to origin")
    );

    app.run_on_state(|st| st.capturing.set(true));
    assert!(
        app.tree
            .has_text("Capture active: replay runs through active rules and logs to list")
    );

    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(
        app.tree
            .has_text("抓包开启中：重放请求将经过当前规则并记录到列表")
    );
    app.run_on_state(|st| st.capturing.set(false));
    assert!(app.tree.has_text("抓包未开启：请求将直连源站发送"));
    app.run_on_state(|st| st.set_language(Lang::En));

    // 2) Inject structured ReplayOutcome -> verifies Summary status pill, tabular timing/size,
    // tappable Response Headers copy, pretty JSON body, and Copy Body button.
    let payload = br#"{"host":"api.vicanso.dev","created":true}"#;
    let expected_size = zniff_core::present::bytes(payload.len());
    app.run_on_state(move |st| {
        st.replay_result.set(Some(Ok(ReplayOutcome {
            status: 201,
            status_text: "Created".to_string(),
            elapsed_ms: 42,
            headers: vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("x-trace".to_string(), "trace-vicanso-99".to_string()),
            ],
            body: payload.to_vec(),
        })));
    });

    assert!(app.tree.has_text("201 Created"));
    assert!(app.tree.has_tabular_nums_for_text_containing("201 Created"));
    assert!(app.tree.has_tabular_nums_for_text_containing("42 ms"));
    assert!(
        app.tree
            .has_tabular_nums_for_text_containing(&expected_size)
    );
    assert!(app.tree.has_text("Response Headers · 2"));
    assert!(
        app.tree
            .has_text_containing("\"host\": \"api.vicanso.dev\"")
    );

    let copy_size = app
        .tree
        .effective_size_for_test_id("replay-copy-body")
        .expect("replay-copy-body size");
    assert!(copy_size.height.0 >= TOUCH_TARGET_MIN_PT);
    assert!(copy_size.width.0 >= TOUCH_TARGET_MIN_PT);

    assert!(app.tree.press_text(&mut app.core, "trace-vicanso-99"));
    assert_eq!(app.tree.last_clipboard(), Some("trace-vicanso-99"));
    assert!(app.tree.has_text("Copied x-trace"));

    assert!(app.tree.press_test_id(&mut app.core, "replay-copy-body"));
    assert!(
        app.tree
            .last_clipboard()
            .is_some_and(|s| s.contains("\"created\": true"))
    );
    assert!(app.tree.has_text("Copied response body"));

    // Verify Chinese localized inspector headers & action labels.
    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(app.tree.has_text("响应摘要"));
    assert!(app.tree.has_text("响应头 · 2"));
    assert!(app.tree.has_text("响应正文"));
    assert!(app.tree.has_text("复制响应"));
    app.run_on_state(|st| st.set_language(Lang::En));

    // 3) Error outcome renders `ERR` status pill + error message.
    app.run_on_state(|st| {
        st.replay_result
            .set(Some(Err("connect api.vicanso.dev timed out".to_string())));
    });
    assert!(app.tree.has_text("ERR"));
    assert!(app.tree.has_text("connect api.vicanso.dev timed out"));

    // 4) A -> B switching `open_replay_for_flow(id_b)` clears previous `replay_result`.
    app.run_on_state(move |st| st.open_replay_for_flow(id_b));
    assert!(app.snap().replay_open);
    assert!(!app.tree.has_text("ERR"));
    assert!(!app.tree.has_text("201 Created"));
}
