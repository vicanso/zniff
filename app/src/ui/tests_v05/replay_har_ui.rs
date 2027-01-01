//! Headless UI tests for `replay-har` quick rules, rule badges, and one-click session tab mock replay.

use super::*;
use crate::ui::rule_assist::fill_draft_signals_from_rule_line;
use zniff_ui::rule_badges::rule_glyph_for_verb;

fn write_test_har_for_ui(path: &std::path::Path) {
    let mut s = session::Session::default();
    let id = s.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/health".into(),
        url: "https://api.vicanso.dev/v1/health".into(),
        request_headers: Vec::new(),
    });
    s.set_response(
        id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
        Some(session::Protocol::Http11),
    );
    s.append_body(id, Direction::Response, br#"{"ok":true}"#);
    let flows: Vec<_> = s.iter().cloned().collect();
    let doc = crate::har::export_har_with_redact(&flows, &redact::RedactOptions::default());
    std::fs::write(path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
}

#[test]
fn replay_har_quick_rule_form_edit_roundtrip_and_badge_zh_en() {
    let _data_dir_guard = lock_shared_data_dir();
    assert_eq!(rule_glyph_for_verb("replay-har"), Glyph::RuleMap);
    assert_eq!(quick_kind(18), crate::rules::QuickRule::ReplayHar);
    assert_eq!(quick_kind(18).label(), ("HAR 回放", "HAR Replay"));

    #[component]
    fn ReplayQuickHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("replay-quick");
        let profiles = make_profiles();
        let draft = make_rule_draft();
        let open = signal(true);
        let target = RuleEditTarget::from_profiles(profiles);
        view()
            .w(px(720.0))
            .h(px(460.0))
            .flex_col()
            .child(quick_add_section(target, controls, draft, open))
            .child(
                view()
                    .on_press(move || {
                        assert!(fill_draft_signals_from_rule_line(
                            "replay-har api.vicanso.dev/v1 \"/tmp/cap.har\" fallback op=GetOrder",
                            draft
                        ));
                    })
                    .child(text("FILL_REPLAY_HAR")),
            )
            .child(text(move || {
                format!(
                    "KIND:{} HOST:{} PATH:{} FROM:{} FB:{} RULES:{}",
                    draft.kind.get(),
                    draft.host.get(),
                    draft.path.get(),
                    draft.from.get(),
                    draft.modes.replay_fallback.get(),
                    profiles.rules.get().trim()
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ReplayQuickHarness>(Size::new(px(720.0), px(460.0)));
        assert!(tree.press_text(&mut core, "FILL_REPLAY_HAR"));
        assert!(tree.has_text_containing(
            "KIND:18 HOST:api.vicanso.dev PATH:/v1 FROM:/tmp/cap.har FB:true"
        ));
        assert!(tree.has_text(t(lang, "HAR 回放", "HAR Replay")));
        assert!(tree.has_text(t(lang, "仅回放", "Strict 404")));
        assert!(tree.has_text(t(lang, "回源", "Fallback")));

        // Toggle back to strict (non-fallback) and submit via UI button.
        assert!(tree.press_text(&mut core, t(lang, "仅回放", "Strict 404")));
        assert!(tree.press_text(&mut core, t(lang, "确认添加", "Add")));
        assert!(
            tree.has_text_containing(
                "RULES:replay-har api.vicanso.dev/v1 /tmp/cap.har op=GetOrder"
            )
        );
    }
}

#[test]
fn imported_har_tab_replay_as_mock_button_generates_and_enables_rule_zh_en() {
    let _data_dir_guard = lock_shared_data_dir();
    let dir = std::env::temp_dir().join(format!("zniff-ui-rhar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let har_path = dir.join("vicanso-mock.har");
    write_test_har_for_ui(&har_path);

    let har_str = har_path.display().to_string();
    thread_local! {
        static HAR_PATH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    }
    HAR_PATH.with(|cell| *cell.borrow_mut() = har_str.clone());

    #[component]
    fn TabReplayMockHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("tab-replay-mock");
        let profiles = make_profiles();
        profiles.rules_on.set(false);
        controls.hub.set_rules_enabled(false);
        provide_context(profiles);

        let har_file = HAR_PATH.with(|c| c.borrow().clone());
        import_har_file(&controls, &har_file);
        open_imported_flows_tab(&controls, "/tmp/in-memory-only.har", Vec::new());
        // Switch back to the disk-backed HAR tab (id = 1).
        assert!(switch_tab(&controls, 1));

        let tabs = signal(session_tab_summaries(&controls, 0));
        let active_tab = signal(active_tab_id(&controls));
        let selected = signal(None);
        let baseline = signal(None);
        let compose = make_compose();
        let seq_builder = make_seq_builder();

        provide_context(SessionTabBarProps {
            tabs,
            active_tab,
            controls: controls.clone(),
            selected,
            baseline,
            compose,
            seq_builder,
        });

        let c_snap = controls.clone();
        view()
            .w(px(880.0))
            .h(px(140.0))
            .flex_col()
            .child(session_tab_bar())
            .child(text(move || {
                let r_on = profiles.rules_on.get();
                let hub_on = c_snap.hub.rules_enabled();
                let rules_now = profiles.rules.get();
                let st = lock_status(&c_snap).text(lang);
                format!(
                    "RON:{r_on} HON:{hub_on} LINES:{} RULES:{} STATUS:{st}",
                    rules_now.lines().filter(|l| !l.trim().is_empty()).count(),
                    rules_now.trim()
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<TabReplayMockHarness>(Size::new(px(880.0), px(140.0)));
        let btn_label = t(lang, "作为 Mock 回放", "Replay as Mock");

        // Disk-backed HAR tab displays the button; switching to in-memory tab hides it.
        assert!(tree.has_text(btn_label));
        assert!(tree.press_matching(&mut core, |s| s.contains("in-memory-only.har")));
        assert!(!tree.has_text(btn_label));

        // Switch back to disk-backed HAR tab and press `Replay as Mock`.
        assert!(tree.press_matching(&mut core, |s| s.contains("vicanso-mock.har")));
        assert!(tree.has_text(btn_label));
        assert!(tree.press_text(&mut core, btn_label));
        assert!(tree.has_text_containing("RON:true HON:true LINES:1"));
        assert!(tree.has_text_containing("replay-har api.vicanso.dev"));
        assert!(tree.has_text_containing("fallback"));
        assert!(tree.has_text_containing(t(
            lang,
            "已为 api.vicanso.dev 启用 HAR 回放",
            "Enabled replay-har for api.vicanso.dev"
        )));

        // Re-clicking does not duplicate the generated rule.
        assert!(tree.press_text(&mut core, btn_label));
        assert!(tree.has_text_containing("LINES:1"));
    }

    let _ = std::fs::remove_dir_all(&dir);
}
