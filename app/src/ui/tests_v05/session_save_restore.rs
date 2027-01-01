//! Headless UI tests for manual session save/open, shortcuts, and restore-to-live roundtrip.

use super::*;
use crate::ui::command_palette::{CommandPaletteState, build_command_items};
use crate::ui::shortcuts_modal::{SHORTCUT_SECTIONS, format_shortcut_badge};
use nsh_core::keymap::Keystroke;
use nsh_core::platform::Os;
use std::collections::BTreeMap;

fn seed_rich_saved_har() -> serde_json::Value {
    let mut s = session::Session::default();
    let api_id = s.open(session::FlowDraft {
        protocol: session::Protocol::Http2,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/checkout".into(),
        url: "https://api.vicanso.dev/v1/checkout".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    s.append_body(api_id, Direction::Request, br#"{"cart":7}"#);
    s.set_response(
        api_id,
        200,
        vec![("content-type".into(), "application/grpc".into())],
        Some(session::Protocol::Http2),
    );
    s.append_body(api_id, Direction::Response, br#"{"ok":true}"#);
    s.set_response_trailers(api_id, vec![("grpc-status".into(), "0".into())]);
    s.mark_finished(api_id);
    s.set_conn_info(
        api_id,
        session::ConnInfo {
            dns_ms: Some(2),
            tcp_ms: Some(7),
            tls_ms: Some(11),
            reused: true,
            server_addr: "198.51.100.42:443".into(),
            tls_version: "TLS 1.3".into(),
            client_cert: String::new(),
            dialed_before_start: false,
        },
    );
    s.set_pinned(api_id, true);
    s.set_comment(api_id, "golden checkout");
    s.set_color(api_id, Some("amber".into()));
    s.set_rule_hit_details(
        api_id,
        "header",
        vec![session::RuleHit {
            group_name: Some("vicanso".into()),
            line_no: 4,
            verb: "header".into(),
        }],
    );

    let ws_id = s.open(session::FlowDraft {
        protocol: session::Protocol::WebSocket,
        method: "GET".into(),
        host: "ws.vicanso.dev".into(),
        path: "/stream".into(),
        url: "wss://ws.vicanso.dev/stream".into(),
        request_headers: Vec::new(),
    });
    s.set_response(ws_id, 101, Vec::new(), Some(session::Protocol::WebSocket));
    s.add_message(ws_id, Direction::Request, "文本", "hello");
    s.add_message(ws_id, Direction::Response, "文本", "world");
    s.mark_finished(ws_id);

    let m_id = s.add_marker("saved-checkpoint");
    s.set_pinned(m_id, true);
    s.set_color(m_id, Some("blue".into()));

    let flows: Vec<_> = s.iter().cloned().collect();
    crate::har::export_har_with_redact(&flows, &redact::RedactOptions::default())
}

#[test]
fn session_shortcuts_and_palette_cover_save_open_and_restore_zh_en() {
    for action in [ShortcutAction::SaveSession, ShortcutAction::OpenSession] {
        assert!(ShortcutAction::ALL.contains(&action));
        assert!(
            config::SHORTCUT_DEFAULTS
                .iter()
                .any(|&(id, spec)| id == action.id() && spec == action.default_spec())
        );
        let apple_ks = Keystroke::parse_with(action.default_spec(), true).expect("apple keystroke");
        let other_ks =
            Keystroke::parse_with(action.default_spec(), false).expect("other keystroke");
        assert!(apple_ks.reserved(Os::MacOs).is_none());
        assert!(other_ks.reserved(Os::Linux).is_none());
        assert!(other_ks.reserved(Os::Windows).is_none());
        assert!(
            SHORTCUT_SECTIONS
                .iter()
                .flat_map(|s| s.items)
                .any(|item| item.action == Some(action))
        );
        assert!(!format_shortcut_badge(action.default_spec(), true).is_empty());
    }

    for lang in [Lang::Zh, Lang::En] {
        let on_live = build_command_items(CommandPaletteState {
            lang,
            running: false,
            proxy_on: false,
            has_rows: true,
            has_selection: false,
            selected_color: None,
            active_tab_read_only: false,
            layout_mode: config::LayoutMode::Split,
            sidebar_collapsed: false,
            pretty: true,
            default_json_tree: false,
            show_non_http: false,
            adb_count: 0,
            network_preset: None,
            theme_mode: config::ThemeMode::System,
            action_scripts: Vec::new(),
            shortcut_overrides: BTreeMap::new(),
        });
        let save_cmd = on_live.iter().find(|c| c.id == "save_session").unwrap();
        let open_cmd = on_live.iter().find(|c| c.id == "open_session").unwrap();
        let restore_live = on_live.iter().find(|c| c.id == "restore_to_live").unwrap();
        assert_eq!(save_cmd.shortcut.as_deref(), Some("mod+s"));
        assert_eq!(open_cmd.shortcut.as_deref(), Some("mod+o"));
        assert!(restore_live.disabled);

        let on_imported = build_command_items(CommandPaletteState {
            lang,
            running: false,
            proxy_on: false,
            has_rows: true,
            has_selection: false,
            selected_color: None,
            active_tab_read_only: true,
            layout_mode: config::LayoutMode::Split,
            sidebar_collapsed: false,
            pretty: true,
            default_json_tree: false,
            show_non_http: false,
            adb_count: 0,
            network_preset: None,
            theme_mode: config::ThemeMode::System,
            action_scripts: Vec::new(),
            shortcut_overrides: BTreeMap::new(),
        });
        assert!(
            !on_imported
                .iter()
                .find(|c| c.id == "restore_to_live")
                .unwrap()
                .disabled
        );
    }
}

#[test]
fn more_menu_exposes_save_and_open_session_zh_en() {
    #[component]
    fn MoreSessionMenuHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("more-session-io");
        let profiles = make_profiles();
        let open = signal(true);
        view().w(px(360.0)).h(px(720.0)).child(more_menu(
            open,
            || {},
            || {},
            || {},
            controls,
            signal(Vec::new()),
            profiles.filter,
            signal(Phase::Empty),
            signal(String::new()),
            profiles,
            make_compose(),
            make_seq_builder(),
            signal(None),
            signal(UpdateState::default()),
        ))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (_core, tree) = mount::<MoreSessionMenuHarness>(Size::new(px(360.0), px(720.0)));
        assert!(tree.has_text(t(lang, "保存会话…", "Save session…")));
        assert!(tree.has_text(t(lang, "打开会话…", "Open session…")));
    }
}

#[test]
fn open_saved_har_tab_and_restore_to_live_session_preserves_metadata_zh_en() {
    #[component]
    fn RestoreTabHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("restore-tab-live");
        let existing_id = controls.hub.with_session(|s| {
            let id = s.open(session::FlowDraft {
                protocol: session::Protocol::Http11,
                method: "GET".into(),
                host: "test.vicanso.dev".into(),
                path: "/live-existing".into(),
                url: "https://test.vicanso.dev/live-existing".into(),
                request_headers: Vec::new(),
            });
            s.mark_finished(id);
            id
        });
        assert_eq!(existing_id, 1);

        let har_doc = seed_rich_saved_har();
        let items = crate::har::import_har(&har_doc);
        assert_eq!(items.len(), 3);
        open_imported_flows_tab(&controls, "/tmp/vicanso-saved.har", items);
        assert!(is_active_tab_read_only(&controls));

        let tabs = signal(session_tab_summaries(&controls, 1));
        let active_tab = signal(active_tab_id(&controls));
        let selected = signal(Some(1_u64));
        let baseline = signal(baseline_id_for_active_tab(&controls));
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
            .w(px(860.0))
            .h(px(140.0))
            .flex_col()
            .child(session_tab_bar())
            .child(text(move || {
                let active = active_tab.get();
                let (live_len, has_pin, has_rule, has_trailer, has_ws, has_marker_color) =
                    c_snap.hub.with_session(|s| {
                        let flows: Vec<_> = s.iter().collect();
                        let api = flows.iter().find(|f| f.host == "api.vicanso.dev");
                        let ws = flows.iter().find(|f| f.host == "ws.vicanso.dev");
                        let mk = flows.iter().find(|f| f.is_marker());
                        (
                            flows.len(),
                            api.is_some_and(|f| f.pinned && f.comment == "golden checkout" && f.color() == Some("amber")),
                            api.is_some_and(|f| f.rule_hits.len() == 1 && f.rule_hits[0].verb == "header"),
                            api.is_some_and(|f| !f.response_trailers().is_empty()),
                            ws.is_some_and(|f| f.messages.len() == 2),
                            mk.is_some_and(|f| f.pinned && f.color() == Some("blue")),
                        )
                    });
                let status_str = lock_status(&c_snap).text(lang);
                format!(
                    "ACTIVE:{active} LEN:{live_len} META:{has_pin}/{has_rule}/{has_trailer}/{has_ws}/{has_marker_color} STATUS:{status_str}"
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<RestoreTabHarness>(Size::new(px(860.0), px(140.0)));
        let restore_label = t(lang, "恢复到主会话", "Restore to live session");

        assert!(tree.has_text_containing("vicanso-saved.har (3)"));
        assert!(tree.has_text(restore_label));
        assert!(tree.has_text_containing("ACTIVE:1 LEN:1 META:false/false/false/false/false"));

        // Switching to Live hides the restore action.
        assert!(tree.press_matching(&mut core, |s| s.contains(t(lang, "实时会话", "Live"))));
        assert!(!tree.has_text(restore_label));

        // Switch back to the imported tab -> restore button reappears, click it to restore!
        assert!(tree.press_matching(&mut core, |s| s.contains("vicanso-saved.har")));
        assert!(tree.has_text(restore_label));
        assert!(tree.press_text(&mut core, restore_label));

        assert!(tree.has_text_containing("ACTIVE:0 LEN:4 META:true/true/true/true/true"));
        assert!(!tree.has_text(restore_label));
        assert!(tree.has_text_containing("vicanso-saved.har"));
        assert!(tree.has_text_containing(t(
            lang,
            "已恢复 3 条流量到主会话",
            "Restored 3 flows to live session"
        )));
    }
}
