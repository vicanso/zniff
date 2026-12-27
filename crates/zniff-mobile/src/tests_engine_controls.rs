use nsh_core::prelude::*;
use zniff_core::i18n::Lang;

use crate::host_bridge::{HostCommand, HostEvent, MobileCaptureMode, MobileDnsMode};
use crate::mobile_prefs::load_mobile_prefs;
use crate::state::MobileTab;
use crate::tests_harness::{MountedMobile, UiTempDir, phone_env, tablet_env};

#[test]
fn capture_engine_dns_mode_and_block_quic_persist_and_forward_in_vpn_start() {
    let dir = UiTempDir::new("capture-engine-prefs");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    assert_eq!(app.snap().dns_mode, MobileDnsMode::FakeDns);
    assert!(app.snap().block_quic);

    app.run_on_state(|st| st.switch_tab(MobileTab::Settings));
    assert!(app.tree.has_text("Capture Engine"));
    assert!(app.tree.has_text("FakeDNS"));
    assert!(app.tree.has_text("Relay & Snoop"));
    assert!(app.tree.has_text("Block QUIC (Force HTTPS)"));

    // Toggle DNS mode & Block QUIC while idle -> updates signals and persists to disk.
    assert!(app.tree.press_test_id(&mut app.core, "dns-mode-relay"));
    assert_eq!(app.snap().dns_mode, MobileDnsMode::RelayAndSnoop);

    assert!(
        app.tree
            .press_text(&mut app.core, "Block QUIC (Force HTTPS)")
    );
    assert!(!app.snap().block_quic);

    let saved = load_mobile_prefs(&dir.0.join("ca"));
    assert_eq!(saved.dns_mode, MobileDnsMode::RelayAndSnoop);
    assert!(!saved.block_quic);

    // Changing while capturing is active notifies user to restart capture.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 0,
            bytes_out: 0,
            uptime_secs: 1,
            memory_pressure: false,
            error: None,
        });
    });
    assert!(app.tree.press_test_id(&mut app.core, "dns-mode-fakedns"));
    assert!(app.tree.has_text("Saved; restart capture to apply"));
    assert!(app.tree.press_test_id(&mut app.core, "dns-mode-relay"));

    drop(app);

    // Cold relaunch restores persisted DNS & QUIC preferences and forwards them in VpnStartPayload.
    let mut restored = MountedMobile::mount_restored(
        &dir,
        tablet_env(Size {
            width: px(1024.0),
            height: px(768.0),
        }),
    );
    assert_eq!(restored.snap().dns_mode, MobileDnsMode::RelayAndSnoop);
    assert!(!restored.snap().block_quic);

    restored.run_on_state(|st| {
        st.vpn_disclosure_accepted.set(true);
        st.apply_host_event(HostEvent::CaTrustChanged {
            trusted: true,
            detail: "Trusted".into(),
        });
    });
    let _ = restored.mock.take_commands();
    assert!(restored.tree.press_text(&mut restored.core, "Start"));
    let cmds = restored.mock.take_commands();
    assert!(matches!(
        cmds.as_slice(),
        [HostCommand::VpnStart(p)]
            if p.dns_mode == MobileDnsMode::RelayAndSnoop && !p.drop_quic_on_fakedns
    ));
}

#[test]
fn memory_pressure_host_event_updates_toolbar_status_and_resets_on_stop() {
    let dir = UiTempDir::new("memory-pressure-ui");
    let mut app = MountedMobile::mount(
        &dir,
        phone_env(Size {
            width: px(390.0),
            height: px(844.0),
        }),
    );

    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 120,
            bytes_out: 80,
            uptime_secs: 1,
            memory_pressure: false,
            error: None,
        });
    });
    assert!(app.snap().capturing);
    assert!(!app.snap().vpn_memory_pressure);
    assert!(!app.tree.has_text_containing("Memory Guard"));

    // Transition into 50 MB memory-pressure passthrough -> EN and ZH status append badge.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 240,
            bytes_out: 160,
            uptime_secs: 2,
            memory_pressure: true,
            error: None,
        });
    });
    assert!(app.snap().vpn_memory_pressure);
    assert!(app.tree.has_text_containing("Memory Guard"));

    app.run_on_state(|st| st.set_language(Lang::Zh));
    assert!(app.tree.has_text_containing("内存保护直通"));

    // Recovery event clears warning cleanly while still capturing.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 300,
            bytes_out: 200,
            uptime_secs: 4,
            memory_pressure: false,
            error: None,
        });
    });
    assert!(!app.snap().vpn_memory_pressure);
    assert!(!app.tree.has_text_containing("内存保护直通"));

    // Stopping VPN resets vpn_memory_pressure even if host event carried active=false + memory_pressure=true.
    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: true,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 350,
            bytes_out: 220,
            uptime_secs: 5,
            memory_pressure: true,
            error: None,
        });
    });
    assert!(app.snap().vpn_memory_pressure);

    app.run_on_state(|st| {
        st.apply_host_event(HostEvent::VpnStateChanged {
            active: false,
            mode: MobileCaptureMode::LocalMitm,
            bytes_in: 0,
            bytes_out: 0,
            uptime_secs: 0,
            memory_pressure: true,
            error: None,
        });
    });
    assert!(!app.snap().capturing);
    assert!(!app.snap().vpn_memory_pressure);
    assert!(!app.tree.has_text_containing("内存保护直通"));
}
