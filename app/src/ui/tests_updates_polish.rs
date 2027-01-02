//! Headless UI tests for Item 4 desktop polish: narrow footer idle label,
//! Settings Updates mirror URL validation/save/clear, and About & Legal links.

use std::cell::Cell;

use nsh_core::{AccessibilityRole, EventKind, Size, ViewKind};

use super::tests_v05::{
    make_ca_signals, make_compose, make_controls, make_profiles, make_seq_builder, mount,
    provide_base_contexts,
};
use super::*;

thread_local! {
    static TEST_LANG: Cell<Lang> = const { Cell::new(Lang::Zh) };
}

#[component]
fn NarrowFooterHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("narrow-footer");
    let profiles = make_profiles();
    provide_context(profiles);

    let running = signal(false);
    let listen = signal(String::new());
    let listen_all = signal(false);
    let selected = signal(None);

    view().w_full().h(px(40.0)).child(footer(
        listen,
        running,
        signal("0 KB".into()),
        signal(0_u64),
        signal("8878".into()),
        signal("127.0.0.1".into()),
        signal(String::new()),
        signal(Vec::new()),
        signal(String::new()),
        listen_all,
        AccessControlProps {
            open: profiles.access_open,
            proxy_auth: profiles.proxy_auth,
            allow_hosts: profiles.allow_hosts,
            allow_hosts_strict: profiles.allow_hosts_strict,
            allow_hosts_locked: profiles.allow_hosts_locked,
            allow_denied: profiles.allow_denied,
            controls: controls.clone(),
        },
        signal(None),
        signal(false),
        ConnectHubProps {
            controls: controls.clone(),
            running,
            listen,
            listen_all,
            proxy_auth: profiles.proxy_auth,
            ca_ui: make_ca_signals(false),
            use_system_proxy: signal(false),
            adb_count: signal(0),
            tp_active: signal(false),
            tp_status: signal(crate::transparent_proxy::TransparentProxyStatus::default()),
            tp_apps: signal(Vec::new()),
            selected,
            install_ca: Rc::new(|| {}),
            toggle_system_proxy: Rc::new(|| {}),
            qr_open: signal(false),
            pending_qr: signal(false),
        },
        WatchPopoverProps {
            open: profiles.watch_open,
            rules: profiles.watch_rules,
            eval: signal(crate::watch::WatchEvaluation::default()),
            effective_filter: signal(String::new()),
            list_filter: signal(String::new()),
            selected,
            active_tab: signal(0),
            baseline: signal(None),
            primary_filter: signal(String::new()),
            filter_enabled: signal(true),
            controls: controls.clone(),
        },
        controls,
    ))
}

#[test]
fn footer_shows_compact_idle_when_narrow_and_full_label_when_wide_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (_core_narrow, narrow_tree) =
            mount::<NarrowFooterHarness>(Size::new(px(780.0), px(640.0)));
        assert!(
            narrow_tree.has_text(t(lang, "未监听", "Idle")),
            "expected compact idle label at 780px in {lang:?}, got {:?}",
            narrow_tree.all_live_texts()
        );
        assert!(
            !narrow_tree.has_text(t(lang, "监听尚未开始", "Not listening")),
            "780px footer must not render long idle string in {lang:?}"
        );

        let (_core_wide, wide_tree) =
            mount::<NarrowFooterHarness>(Size::new(px(1200.0), px(760.0)));
        assert!(
            wide_tree.has_text(t(lang, "监听尚未开始", "Not listening")),
            "expected full not-listening label at 1200px in {lang:?}, got {:?}",
            wide_tree.all_live_texts()
        );
    }
}

#[component]
fn SettingsUpdatesHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("updates-polish");
    let profiles = make_profiles();
    let props = SettingsWindowProps {
        profiles,
        controls,
        ca_ui: make_ca_signals(false),
        running: signal(false),
        listen: signal(String::new()),
        proxy_on: signal(false),
        port_text: signal("8878".into()),
        listen_all: signal(false),
        pretty: signal(true),
        seq_builder: make_seq_builder(),
        rows: signal(Vec::new()),
        compose: make_compose(),
        selected: signal(None),
        shown_phase: signal(Phase::Empty),
        update_state: signal(UpdateState::default()),
        install_ca: Rc::new(|| {}),
        remove_ca: Rc::new(|| {}),
        toggle_proxy: Rc::new(|| {}),
    };
    view()
        .w(px(740.0))
        .h(px(640.0))
        .child(settings_updates_tab(props))
        .child(text(move || {
            SharedString::from(format!("MIRROR={}", profiles.update_mirror_url.get()))
        }))
}

#[test]
fn settings_updates_validates_mirror_saves_clears_and_renders_legal_links() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<SettingsUpdatesHarness>(Size::new(px(740.0), px(640.0)));

        assert!(tree.has_text(t(
            lang,
            "更新镜像源（可选）",
            "Update Mirror URL (Optional)"
        )));
        assert!(tree.has_text(t(lang, "关于与法务信息", "About & Legal")));

        // Verify all 4 About & Legal links render with native Link accessibility role.
        let link_nodes = tree
            .live_node_ids()
            .into_iter()
            .filter(|id| tree.roles.get(id) == Some(&AccessibilityRole::Link))
            .count();
        assert_eq!(
            link_nodes, 4,
            "expected 4 native Link items for About & Legal"
        );
        for (zh, en, url) in [
            ("官网", "Website", "https://zniff.dev"),
            ("文档", "Documentation", "https://zniff.dev/docs"),
            ("隐私政策", "Privacy Policy", "https://zniff.dev/privacy"),
            ("服务条款 / EULA", "Terms / EULA", "https://zniff.dev/terms"),
        ] {
            assert!(tree.has_text(t(lang, zh, en)));
            assert!(tree.has_text(url));
        }

        let input_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| {
                tree.kinds.get(id) == Some(&ViewKind::Input)
                    && tree.placeholders.get(id).map(String::as_str) == Some("https://...")
            })
            .expect("mirror URL input");

        // 1) Invalid non-loopback http:// URL must be rejected cleanly without saving.
        tree.set_input_text(
            &mut core,
            input_id,
            EventKind::ChangeText,
            "http://remote.vicanso.dev",
            1,
        );
        assert!(tree.press_text(&mut core, t(lang, "保存", "Save")));
        assert!(tree.has_text(t(
            lang,
            "镜像地址无效：请使用 https://…（仅本机回环测试允许 http://）",
            "Invalid mirror URL: use https://… (http:// is allowed only for loopback)",
        )));
        assert!(tree.has_text("MIRROR="));

        // 2) Valid HTTPS mirror URL normalizes trailing slash, saves, and clears error.
        tree.set_input_text(
            &mut core,
            input_id,
            EventKind::ChangeText,
            "https://mirror.vicanso.dev/releases/",
            2,
        );
        assert!(tree.press_text(&mut core, t(lang, "保存", "Save")));
        assert!(!tree.has_text(t(
            lang,
            "镜像地址无效：请使用 https://…（仅本机回环测试允许 http://）",
            "Invalid mirror URL: use https://… (http:// is allowed only for loopback)",
        )));
        assert!(tree.has_text("MIRROR=https://mirror.vicanso.dev/releases"));

        // 3) Clear button uses single reset transition helper to wipe mirror & saved state.
        assert!(tree.press_text(&mut core, t(lang, "清空", "Clear")));
        assert!(tree.has_text("MIRROR="));
        assert!(!tree.has_text("MIRROR=https://mirror.vicanso.dev/releases"));
    }
}
