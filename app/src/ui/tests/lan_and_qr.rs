use super::*;

#[test]
fn is_listening_lan_only_matches_unspecified_ipv4() {
    assert!(is_listening_lan("0.0.0.0:8877"));
    assert!(!is_listening_lan("127.0.0.1:8877"));
    assert!(!is_listening_lan(""));
}

#[test]
fn protocol_tunnel_label_is_localized() {
    assert_eq!(Protocol::Tunnel.label_in(Lang::Zh), "隧道");
    assert_eq!(Protocol::Tunnel.label_in(Lang::En), "Tunnel");
    assert_eq!(Protocol::WebSocket.label_in(Lang::En), "WebSocket");
    assert_eq!(Protocol::Http2.label_in(Lang::En), "HTTP/2");
}

#[test]
fn cert_url_uses_only_the_chosen_lan_address() {
    let ip = Ipv4Addr::new(192, 168, 1, 8);
    assert_eq!(cert_url("127.0.0.1:8877", Some(ip)), "");
    assert_eq!(cert_url("0.0.0.0:8877", None), "");
    assert_eq!(cert_url("0.0.0.0:0", Some(ip)), "");
    assert_eq!(
        cert_url("0.0.0.0:8877", Some(ip)),
        "http://192.168.1.8:8877/zniff"
    );
}

#[test]
fn choose_lan_keeps_a_present_choice_then_the_routed_address() {
    let wifi = LanAddr {
        name: "en0".into(),
        ip: Ipv4Addr::new(192, 168, 1, 8),
    };
    let vpn = LanAddr {
        name: "utun3".into(),
        ip: Ipv4Addr::new(10, 8, 0, 2),
    };
    let bridge = LanAddr {
        name: "bridge100".into(),
        ip: Ipv4Addr::new(192, 168, 64, 1),
    };
    let addrs = [vpn.clone(), bridge, wifi.clone()];
    assert_eq!(
        choose_lan(&addrs, Some(vpn.ip), "192.168.1.8").map(|addr| addr.ip),
        Some(wifi.ip)
    );
    assert_eq!(
        choose_lan(&addrs, Some(vpn.ip), "10.8.0.2").map(|addr| addr.ip),
        Some(vpn.ip)
    );
    assert_eq!(
        choose_lan(&addrs, Some(vpn.ip), "").map(|addr| addr.ip),
        Some(wifi.ip)
    );
    assert_eq!(
        choose_lan(&addrs, Some(vpn.ip), "10.1.1.1").map(|addr| addr.ip),
        Some(wifi.ip)
    );
    assert_eq!(
        choose_lan(&[], Some(wifi.ip), "").map(|addr| addr.ip),
        Some(wifi.ip)
    );
    assert!(choose_lan(&[], Some(Ipv4Addr::LOCALHOST), "").is_none());
    assert!(choose_lan(&[], Some(Ipv4Addr::new(198, 18, 0, 1)), "").is_none());
}

#[test]
fn usable_v4_skips_addresses_a_phone_cannot_open() {
    assert!(usable_v4(Ipv4Addr::new(192, 168, 1, 8)));
    assert!(usable_v4(Ipv4Addr::new(10, 8, 0, 2)));
    assert!(!usable_v4(Ipv4Addr::UNSPECIFIED));
    assert!(!usable_v4(Ipv4Addr::LOCALHOST));
    assert!(!usable_v4(Ipv4Addr::new(169, 254, 1, 1)));
    assert!(!usable_v4(Ipv4Addr::BROADCAST));
}

#[test]
fn listed_lan_addresses_are_usable_ipv4() {
    for addr in super::lan_addrs() {
        assert!(usable_v4(addr.ip), "{} {}", addr.name, addr.ip);
    }
}

#[test]
fn xdg_download_dir_reads_the_quoted_home_path() {
    let text = "\
# comment
XDG_DESKTOP_DIR=\"$HOME/Desktop\"
XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"
XDG_DOCUMENTS_DIR=\"$HOME/Documents\"
";
    let path = super::xdg_download_dir("/home/ada", text).unwrap();
    assert_eq!(path, std::path::PathBuf::from("/home/ada/Downloads"));
    let absolute = super::xdg_download_dir("/home/ada", "XDG_DOWNLOAD_DIR=/srv/downloads\n");
    assert_eq!(absolute, Some(std::path::PathBuf::from("/srv/downloads")));
    assert!(super::xdg_download_dir("/home/ada", "XDG_DOWNLOAD_DIR=\"\"\n").is_none());
    assert!(super::xdg_download_dir("/home/ada", "XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n").is_none());
}

#[test]
fn default_save_dir_prefers_xdg_downloads_then_home_and_cwd() {
    let base = std::env::temp_dir().join(format!("zniff-save-dir-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let home = base.join("home");
    let custom_dl = home.join("MyDownloads");
    let std_dl = home.join("Downloads");
    let cwd = base.join("cwd");
    std::fs::create_dir_all(&custom_dl).unwrap();
    std::fs::create_dir_all(&std_dl).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();

    let home_str = home.to_string_lossy();
    let user_dirs = "XDG_DOWNLOAD_DIR=\"$HOME/MyDownloads\"\n";
    assert_eq!(
        super::default_save_dir_from(Some(&home_str), Some(user_dirs), Some(&cwd)),
        Some(custom_dl)
    );
    assert_eq!(
        super::default_save_dir_from(Some(&home_str), None, Some(&cwd)),
        Some(std_dl.clone())
    );
    std::fs::remove_dir_all(&std_dl).unwrap();
    assert_eq!(
        super::default_save_dir_from(Some(&home_str), None, Some(&cwd)),
        Some(home.clone())
    );
    assert_eq!(
        super::default_save_dir_from(None, None, Some(&cwd)),
        Some(cwd.clone())
    );

    let exported = base.join("nested").join("export.har");
    super::write_export_file(&exported, b"{\"log\":{}}").unwrap();
    assert_eq!(std::fs::read(&exported).unwrap(), b"{\"log\":{}}");
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn open_files_dialog_uses_system_default_dir_and_guard_prevents_reentry() {
    assert!(super::open_files_dialog().directory.is_none());
    let guard = super::FileDialogGuard::try_acquire();
    assert!(guard.is_some());
    assert!(super::FileDialogGuard::try_acquire().is_none());
    drop(guard);
    assert!(super::FileDialogGuard::try_acquire().is_some());
}

#[test]
fn cli_info_output_handles_version_and_help() {
    assert_eq!(super::cli_info_output(&[]), None);
    assert_eq!(super::cli_info_output(&["--web".into()]), None);
    let expected_ver = format!("zniff {}", env!("CARGO_PKG_VERSION"));
    assert_eq!(
        super::cli_info_output(&["--version".into()]).as_deref(),
        Some(expected_ver.as_str())
    );
    assert_eq!(
        super::cli_info_output(&["-V".into()]).as_deref(),
        Some(expected_ver.as_str())
    );
    let help = super::cli_info_output(&["--help".into()]).expect("help text");
    assert!(help.contains(&expected_ver));
    assert!(help.contains("--web"));
    assert!(help.contains("--relay"));
    assert!(help.contains("--mcp"));
    assert_eq!(
        super::cli_info_output(&["-h".into()]).as_deref(),
        Some(help.as_str())
    );
}

#[test]
fn app_and_source_device_classification_works() {
    use crate::session::{FacetKind, classify_client_facet_kind};

    assert_eq!(
        classify_client_facet_kind(
            "127.0.0.1 (Microsoft Edge Helper)",
            &[("User-Agent".into(), "Mozilla/5.0".into())]
        ),
        FacetKind::App
    );
    assert_eq!(
        classify_client_facet_kind(
            "10.49.83.239",
            &[(
                "User-Agent".into(),
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)".into()
            )]
        ),
        FacetKind::Mobile
    );
    assert_eq!(
        classify_client_facet_kind(
            "10.49.83.239",
            &[("User-Agent".into(), "okhttp/4.12.0".into())]
        ),
        FacetKind::Mobile
    );
    assert_eq!(
        classify_client_facet_kind(
            "10.49.83.100",
            &[(
                "User-Agent".into(),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)".into()
            )]
        ),
        FacetKind::Desktop
    );
    assert_eq!(
        super::base_app_name("Microsoft Edge Helper"),
        "Microsoft Edge"
    );
    assert_eq!(super::base_app_name("Code Helper"), "Visual Studio Code");
    assert!(matches!(
        super::fallback_app_glyph("Microsoft Edge Helper"),
        crate::icon::Glyph::Globe
    ));
    assert!(matches!(
        super::fallback_app_glyph("curl"),
        crate::icon::Glyph::Prompt
    ));
}

#[test]
fn mobile_qr_mode_switcher_transitions_between_cert_and_pair_views() {
    use super::tests_v05::{TempCleanup, make_controls_at, mount_desktop, provide_base_contexts};
    use std::cell::RefCell;

    let controls = make_controls_at("qr-mode", "0.0.0.0:8877", 8877);
    let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
    thread_local! {
        static TEST_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    }
    TEST_CONTROLS.with(|c| *c.borrow_mut() = Some(controls.clone()));

    #[component]
    fn QrModeHarness() -> impl IntoElement {
        let _ctx = provide_base_contexts(Lang::En);
        let controls = TEST_CONTROLS
            .with(|c| c.borrow().clone())
            .expect("test controls");
        let lan_ip = std::net::Ipv4Addr::new(192, 168, 1, 20);
        let qr_mode = signal(0_u8);
        let pair_ui = super::MobilePairUi {
            payload: signal(None),
            qr_path: signal(String::new()),
            devices: signal(Vec::new()),
        };
        let qr = super::QrPopoverProps {
            listen: signal("0.0.0.0:8877".to_string()),
            lan_url: signal("http://192.168.1.20:8877/zniff".to_string()),
            lan_choice: signal(lan_ip.to_string()),
            lan_addrs: signal(vec![super::LanAddr {
                name: "en0".to_string(),
                ip: lan_ip,
            }]),
            qr_path: signal(String::new()),
            listen_all: signal(true),
            open: signal(true),
            qr_mode,
            controls,
        };
        view()
            .w(px(700.0))
            .h(px(560.0))
            .flex_col()
            .child(super::qr_panel(qr, pair_ui))
            .child(text(move || format!("QR_MODE:{}", qr_mode.get())))
    }

    let (mut core, mut tree) = mount_desktop::<QrModeHarness>(Size {
        width: Points(700.0),
        height: Points(560.0),
    });

    assert!(tree.has_text("Phone install page"));
    assert!(tree.has_text("iOS"));
    assert!(tree.has_text("QR_MODE:0"));
    assert!(!tree.has_text("Refresh Code"));

    assert!(tree.press_text(&mut core, "Pair Device"));
    assert!(tree.has_text("QR_MODE:1"));
    assert!(tree.has_text("Mobile Sync Pairing"));
    assert!(tree.has_text("Refresh Code"));
    assert!(tree.has_text("6-Digit Pair PIN"));
    assert!(tree.has_text("Pair URI"));
    assert!(tree.has_text("CA SHA-256 Fingerprint"));
    assert!(tree.has_text_containing("zniff://pair?"));
    assert!(tree.has_text("No paired devices yet. Scan this QR with the zniff mobile app."));

    let first_payload = controls
        .hub
        .mobile_sync()
        .active_pairing()
        .expect("pair payload populated");
    let first_token = first_payload.pair_token.clone();
    assert_eq!(first_payload.pair_code.len(), 6);
    assert!(
        tree.has_text(&first_payload.formatted_pair_code()),
        "formatted 6-digit PIN should appear in Pair Device panel"
    );
    assert!(tree.has_text_containing(&first_token));

    assert!(tree.press_text(&mut core, "Refresh Code"));
    let refreshed_payload = controls
        .hub
        .mobile_sync()
        .active_pairing()
        .expect("refreshed payload populated");
    let refreshed_token = refreshed_payload.pair_token.clone();
    assert_ne!(refreshed_token, first_token);
    assert_eq!(refreshed_payload.pair_code.len(), 6);
    assert!(tree.has_text(&refreshed_payload.formatted_pair_code()));
    assert!(tree.has_text_containing(&refreshed_token));

    assert!(tree.press_text(&mut core, "Cert Install"));
    assert!(tree.has_text("QR_MODE:0"));
    assert!(tree.has_text("Phone install page"));
    assert!(!tree.has_text("Refresh Code"));

    assert!(tree.press_text(&mut core, "Pair Device"));
    assert!(tree.has_text("QR_MODE:1"));
    assert!(tree.has_text_containing(&refreshed_token));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn mobile_pair_qr_auto_refreshes_on_localhost_to_lan_transition() {
    use super::tests_v05::{TempCleanup, make_controls_at, mount_desktop, provide_base_contexts};
    use std::cell::RefCell;

    let controls = make_controls_at("qr-lan-refresh", "127.0.0.1:8877", 8877);
    let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
    thread_local! {
        static TEST_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    }
    TEST_CONTROLS.with(|c| *c.borrow_mut() = Some(controls.clone()));

    #[component]
    fn PairLanHarness() -> impl IntoElement {
        let _ctx = provide_base_contexts(Lang::En);
        let controls = TEST_CONTROLS
            .with(|c| c.borrow().clone())
            .expect("test controls");
        let listen = signal("127.0.0.1:8877".to_string());
        let listen_all = signal(false);
        let lan_choice = signal(String::new());
        let lan_addrs = signal(Vec::<super::LanAddr>::new());
        let qr_mode = signal(1_u8);
        let pair_ui = super::MobilePairUi {
            payload: signal(None),
            qr_path: signal(String::new()),
            devices: signal(Vec::new()),
        };
        let qr = super::QrPopoverProps {
            listen,
            lan_url: signal(String::new()),
            lan_choice,
            lan_addrs,
            qr_path: signal(String::new()),
            listen_all,
            open: signal(true),
            qr_mode,
            controls,
        };
        view()
            .w(px(700.0))
            .h(px(580.0))
            .flex_col()
            .child(super::qr_panel(qr, pair_ui))
            .child(
                view()
                    .on_press(move || {
                        let lan_ip = std::net::Ipv4Addr::new(192, 168, 1, 8);
                        lan_addrs.set(vec![super::LanAddr {
                            name: "en0".to_string(),
                            ip: lan_ip,
                        }]);
                        lan_choice.set(lan_ip.to_string());
                        listen_all.set(true);
                        listen.set("0.0.0.0:8877".to_string());
                    })
                    .child(text("SWITCH_TO_LAN")),
            )
    }

    let (mut core, mut tree) = mount_desktop::<PairLanHarness>(Size {
        width: Points(700.0),
        height: Points(580.0),
    });

    let initial = controls
        .hub
        .mobile_sync()
        .active_pairing()
        .expect("initial localhost payload");
    assert_eq!(initial.ips, vec!["127.0.0.1".to_string()]);
    assert!(tree.has_text("Listening on localhost only"));

    assert!(tree.press_text(&mut core, "SWITCH_TO_LAN"));
    let updated = controls
        .hub
        .mobile_sync()
        .active_pairing()
        .expect("refreshed LAN payload");
    assert_ne!(updated.pair_token, initial.pair_token);
    assert_eq!(updated.ips.first().map(String::as_str), Some("192.168.1.8"));
    assert!(tree.has_text_containing(&updated.pair_token));
    assert!(!tree.has_text("Listening on localhost only"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn connect_hub_pairing_trigger_and_two_step_device_revoke() {
    use super::tests_v05::{
        TempCleanup, make_ca_signals, make_controls_at, mount_desktop, provide_base_contexts,
    };
    use std::cell::RefCell;

    let controls = make_controls_at("hub-pair", "0.0.0.0:8877", 8877);
    let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
    let payload = controls.hub.mobile_sync().begin_pairing(
        vec!["192.168.1.8".to_string()],
        8877,
        8877,
        &controls.hub.ca,
        std::time::Duration::from_secs(300),
    );
    controls
        .hub
        .mobile_sync()
        .exchange_pairing(
            crate::mobile_sync::PairExchangeRequest {
                pair_token: payload.pair_token,
                device_name: "iPhone 16".to_string(),
                platform: "ios".to_string(),
                ..Default::default()
            },
            &controls.hub.ca,
            8877,
            8877,
        )
        .expect("pair device for connect hub test");
    assert_eq!(controls.hub.mobile_sync().list_devices().len(), 1);

    thread_local! {
        static TEST_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    }
    TEST_CONTROLS.with(|c| *c.borrow_mut() = Some(controls.clone()));

    #[component]
    fn ConnectHubHarness() -> impl IntoElement {
        let _ctx = provide_base_contexts(Lang::En);
        let controls = TEST_CONTROLS
            .with(|c| c.borrow().clone())
            .expect("test controls");
        let qr_mode = signal(0_u8);
        let qr_open = signal(false);
        let pending_qr = signal(false);
        let props = super::ConnectHubProps {
            controls,
            running: signal(true),
            listen: signal("0.0.0.0:8877".to_string()),
            listen_all: signal(true),
            proxy_auth: signal(String::new()),
            ca_ui: make_ca_signals(true),
            use_system_proxy: signal(false),
            adb_count: signal(0),
            tp_active: signal(false),
            tp_status: signal(crate::transparent_proxy::TransparentProxyStatus::default()),
            tp_apps: signal(Vec::new()),
            selected: signal(None),
            install_ca: Rc::new(|| {}),
            toggle_system_proxy: Rc::new(|| {}),
            qr_open,
            pending_qr,
        };
        view()
            .w(px(720.0))
            .h(px(620.0))
            .flex_col()
            .child(super::connect_hub_popover_with_mode(props, qr_mode))
            .child(text(move || {
                format!(
                    "MODE:{}:OPEN:{}:PEND:{}",
                    qr_mode.get(),
                    qr_open.get(),
                    pending_qr.get()
                )
            }))
    }

    let (mut core, mut tree) = mount_desktop::<ConnectHubHarness>(Size {
        width: Points(720.0),
        height: Points(620.0),
    });

    assert!(tree.has_text("MODE:0:OPEN:false:PEND:false"));
    assert!(!tree.has_text("Mobile Sync Pairing (1)"));

    assert!(tree.press_text(&mut core, "Connect"));
    assert!(tree.has_text("Mobile Sync Pairing (1)"));
    assert!(tree.has_text("Paired Devices"));
    assert!(tree.has_text("iPhone 16 · 协同 · iOS"));
    assert!(tree.has_text("Revoke"));

    assert!(tree.press_text(&mut core, "Revoke"));
    assert!(tree.has_text("Confirm?"));
    assert_eq!(controls.hub.mobile_sync().list_devices().len(), 1);

    assert!(tree.press_text(&mut core, "Confirm?"));
    assert!(controls.hub.mobile_sync().list_devices().is_empty());
    assert!(!tree.has_text("iPhone 16 · 协同 · iOS"));
    assert!(tree.has_text("Mobile Sync Pairing"));

    assert!(tree.press_text(&mut core, "Mobile Sync Pairing"));
    assert!(!tree.has_text("Mobile Sync Pairing"));
    assert!(tree.has_text("MODE:1:OPEN:true:PEND:false"));
}
