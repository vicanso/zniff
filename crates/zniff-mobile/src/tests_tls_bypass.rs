use std::time::SystemTime;

use nsh_core::prelude::*;
use zniff_core::bypass::BypassRules;
use zniff_core::i18n::Lang;
use zniff_core::ring_log::{RingFlowCreated, RingFlowUpdate, RingLogConfig, RingLogSink};
use zniff_core::session::{FlowDraft, Protocol};

use crate::host_bridge::HostCommand;
use crate::mobile_prefs::load_mobile_prefs;
use crate::state::MobileTab;
use crate::state_tls_bypass::{
    SYSTEM_PINNING_BYPASS_HOSTS, effective_mobile_bypass_text, tls_bypass_scope_status,
};
use crate::tests::write_sample_ring_flow;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

#[test]
fn effective_mobile_bypass_text_parses_cleanly_with_core_bypass_rules() {
    // 1. Default Blacklist mode + system pinning protection skips Apple endpoints, decrypts vicanso.dev.
    let sys_only = effective_mobile_bypass_text(false, "", true, false);
    let parsed_sys = BypassRules::parse(&sys_only);
    for host in [
        "apns.push.apple.com",
        "gateway.icloud.com",
        "p04.icloud.com",
        "is1.mzstatic.com",
        "itunes.apple.com",
        "xp.apple.com",
        "albert.apple.com",
        "captive.apple.com",
    ] {
        assert!(
            parsed_sys.skips(host),
            "expected system host {host} skipped"
        );
    }
    assert!(!parsed_sys.skips("api.vicanso.dev"));
    assert_eq!(SYSTEM_PINNING_BYPASS_HOSTS.len(), 8);

    // 2. Blacklist mode + custom entries with pinning off skips only listed/wildcard domains.
    let custom =
        effective_mobile_bypass_text(false, "api.vicanso.dev\n*.pinned.vicanso.dev", false, false);
    let parsed_custom = BypassRules::parse(&custom);
    assert!(parsed_custom.skips("api.vicanso.dev"));
    assert!(parsed_custom.skips("edge.pinned.vicanso.dev"));
    assert!(!parsed_custom.skips("auth.vicanso.dev"));
    assert!(!parsed_custom.skips("gateway.icloud.com"));

    // 3. Whitelist (only:) mode with empty user list safely tunnels all TLS (*).
    let empty_only = effective_mobile_bypass_text(true, "  \n ", true, false);
    assert_eq!(empty_only, "*");
    assert!(BypassRules::parse(&empty_only).skips("api.vicanso.dev"));

    // 4. Whitelist (only:) mode decrypts listed *.vicanso.dev hosts and skips all others.
    let allowlist =
        effective_mobile_bypass_text(true, "api.vicanso.dev, *.staging.vicanso.dev", true, false);
    assert_eq!(allowlist, "only: api.vicanso.dev, *.staging.vicanso.dev");
    let parsed_allow = BypassRules::parse(&allowlist);
    assert!(!parsed_allow.skips("api.vicanso.dev"));
    assert!(!parsed_allow.skips("edge.staging.vicanso.dev"));
    assert!(parsed_allow.skips("other.vicanso.dev"));
    assert!(parsed_allow.skips("gateway.icloud.com"));

    // 5. Global safe passthrough overrides any mode to "*".
    assert_eq!(
        effective_mobile_bypass_text(true, "api.vicanso.dev", false, true),
        "*"
    );
    assert_eq!(
        tls_bypass_scope_status(false, "", true, Lang::En),
        "Bypass System Pinning"
    );
}

#[test]
fn tls_bypass_sheet_dirty_cancel_apply_reload_and_persistence() {
    let dir = UiTempDir::new("tls-bypass-sheet");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");
    write_sample_ring_flow(&sink, "api.vicanso.dev", "/v1/me", 200, b"", b"ok");
    write_sample_ring_flow(&sink, "auth.vicanso.dev", "/oauth/token", 200, b"", b"ok");

    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    // Settings row shows default system-pinning status and opens sheet.
    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.has_text("Bypass System Pinning"));
    assert!(app.tree.press_test_id(&mut app.core, "tls-bypass-open"));
    assert!(app.snap().bypass_sheet_open);
    assert!(app.tree.has_test_id("tls-bypass-apply"));

    // Dirty edits: switch to Only Decrypt + toggle captured host chip -> Esc cancels without side effects.
    let _ = app.mock.take_commands();
    assert!(app.tree.press_test_id(&mut app.core, "tls-mode-only"));
    assert!(app.snap().bypass_mode_only_draft);
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert_eq!(app.snap().bypass_hosts_draft, "api.vicanso.dev");

    app.run_on_state(|st| assert!(st.handle_back_action()));
    assert!(!app.snap().bypass_sheet_open);
    assert!(!app.snap().bypass_mode_only);
    assert!(app.snap().bypass_hosts_text.is_empty());
    assert!(app.mock.take_commands().is_empty());

    // Reopen from Rules tab quick row -> drafts re-seed cleanly to live values.
    app.run_on_state(|st| st.switch_tab(MobileTab::Rules));
    assert!(
        app.tree
            .press_test_id(&mut app.core, "rules-tls-bypass-open")
    );
    assert!(app.snap().bypass_sheet_open);
    assert!(!app.snap().bypass_mode_only_draft);
    assert!(app.snap().bypass_hosts_draft.is_empty());
    assert!(app.snap().system_pinning_draft);

    // Switch to Only Decrypt, select api.vicanso.dev chip, and Apply -> emits VpnReloadRules & persists.
    assert!(app.tree.press_test_id(&mut app.core, "tls-mode-only"));
    assert!(app.tree.press_text(&mut app.core, "api.vicanso.dev"));
    assert!(app.tree.press_test_id(&mut app.core, "tls-bypass-apply"));

    assert!(!app.snap().bypass_sheet_open);
    assert!(app.snap().bypass_mode_only);
    assert_eq!(app.snap().bypass_hosts_text, "api.vicanso.dev");
    assert!(app.tree.has_text("Only 1 Listed Hosts"));
    let cmds = app.mock.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [HostCommand::VpnReloadRules(p)] if p.bypass_text == "only: api.vicanso.dev"
    ));

    let prefs = load_mobile_prefs(&dir.0.join("ca"));
    assert!(prefs.bypass_mode_only);
    assert!(prefs.system_pinning_bypass);
    assert_eq!(prefs.bypass_hosts_text, "api.vicanso.dev");
    drop(app);

    // Cold relaunch restores persisted whitelist mode & system pinning preference cleanly.
    let mut restored = MountedMobile::mount_restored(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );
    assert!(restored.snap().bypass_mode_only);
    assert!(restored.snap().system_pinning_bypass);
    assert_eq!(restored.snap().bypass_hosts_text, "api.vicanso.dev");
    restored.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(restored.tree.has_text("Only 1 Listed Hosts"));
    restored.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(restored.tree.has_text("仅解密 1 个白名单域名"));
    restored.run_on_state(|st| st.set_language(Lang::En));

    // Switch back to Blacklist mode, turn off system pinning, set wildcard domain, and Apply.
    let _ = restored.mock.take_commands();
    assert!(
        restored
            .tree
            .press_test_id(&mut restored.core, "tls-bypass-open")
    );
    assert!(
        restored
            .tree
            .press_test_id(&mut restored.core, "tls-mode-blacklist")
    );
    assert!(!restored.snap().bypass_mode_only_draft);
    restored.run_on_state(|st| {
        st.bypass_sheet.system_pinning_draft.set(false);
        st.bypass_sheet
            .hosts_draft
            .set("*.pinned.vicanso.dev".into());
    });
    assert!(
        restored
            .tree
            .press_test_id(&mut restored.core, "tls-bypass-apply")
    );
    assert!(!restored.snap().bypass_mode_only);
    assert!(!restored.snap().system_pinning_bypass);
    assert!(restored.tree.has_text("Bypass 1 Hosts"));
    let bl_cmds = restored.mock.take_commands();
    assert!(matches!(
        bl_cmds.as_slice(),
        [HostCommand::VpnReloadRules(p)]
            if p.bypass_text == "*.pinned.vicanso.dev"
                && BypassRules::parse(&p.bypass_text).skips("edge.pinned.vicanso.dev")
                && !BypassRules::parse(&p.bypass_text).skips("gateway.icloud.com")
    ));
}

#[test]
fn detail_overview_one_tap_bypass_and_decrypt_actions_work_across_flow_switches() {
    let dir = UiTempDir::new("detail-tls-one-tap");
    let ring_cfg = RingLogConfig::new(dir.0.join("ring"));
    let sink = RingLogSink::open(ring_cfg).expect("open ring");

    // Flow A: failed TLS handshake on api.vicanso.dev (not tunnel passthrough).
    let id_failed = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Http2,
                    method: "GET".into(),
                    host: "api.vicanso.dev".into(),
                    path: "/v1/orders".into(),
                    url: "https://api.vicanso.dev/v1/orders".into(),
                    request_headers: vec![],
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create failed flow");
    sink.append_flow_updated(
        id_failed,
        &RingFlowUpdate {
            error: Some(("TLS handshake failed: unknown ca".into(), None)),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    )
    .expect("update failed flow");

    // Flow B: TLS tunnel passthrough on auth.vicanso.dev.
    let id_passthrough = sink
        .append_flow_created(
            None,
            &RingFlowCreated::from_draft(
                FlowDraft {
                    protocol: Protocol::Tunnel,
                    method: "TLS".into(),
                    host: "auth.vicanso.dev".into(),
                    path: String::new(),
                    url: "https://auth.vicanso.dev".into(),
                    request_headers: vec![],
                },
                None,
                SystemTime::now(),
            ),
        )
        .expect("create passthrough flow");
    sink.append_flow_updated(
        id_passthrough,
        &RingFlowUpdate {
            error: Some(("TLS in bypass list, not decrypted".into(), None)),
            finished_at: Some(SystemTime::now()),
            ..Default::default()
        },
    )
    .expect("update passthrough flow");

    let mut app = MountedMobile::mount(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );

    // Select failed Flow A in default Blacklist mode -> shows Bypass TLS action.
    app.run_on_state(move |st| st.select_flow(id_failed, false));
    assert!(app.tree.has_test_id("detail-bypass-host"));
    assert!(!app.tree.has_test_id("detail-decrypt-host"));
    assert!(app.tree.has_text("Bypass TLS for api.vicanso.dev"));

    let _ = app.mock.take_commands();
    assert!(app.tree.press_test_id(&mut app.core, "detail-bypass-host"));
    assert_eq!(app.snap().bypass_hosts_text, "api.vicanso.dev");
    assert!(app.tree.has_text("Bypassed TLS for api.vicanso.dev"));
    let cmds = app.mock.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [HostCommand::VpnReloadRules(p)] if BypassRules::parse(&p.bypass_text).skips("api.vicanso.dev")
    ));

    // A -> B switch to passthrough Flow B hides Bypass action; enabling only: shows Decrypt action.
    app.run_on_state(move |st| st.select_flow(id_passthrough, false));
    assert!(!app.tree.has_test_id("detail-bypass-host"));
    assert!(!app.tree.has_test_id("detail-decrypt-host"));

    app.run_on_state(|st| {
        st.bypass_mode_only.set(true);
        st.bypass_hosts_text.set(String::new());
    });
    assert!(app.tree.has_test_id("detail-decrypt-host"));
    assert!(app.tree.has_text("Decrypt HTTPS for auth.vicanso.dev"));

    let _ = app.mock.take_commands();
    assert!(app.tree.press_test_id(&mut app.core, "detail-decrypt-host"));
    assert_eq!(app.snap().bypass_hosts_text, "auth.vicanso.dev");
    assert!(
        app.tree
            .has_text("Added auth.vicanso.dev to HTTPS decrypt allowlist")
    );
    let dec_cmds = app.mock.take_commands();
    assert!(matches!(
        dec_cmds.as_slice(),
        [HostCommand::VpnReloadRules(p)] if p.bypass_text == "only: auth.vicanso.dev"
    ));
}
