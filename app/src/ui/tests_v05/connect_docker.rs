//! Headless UI tests for Connect Hub Docker/Container snippet generation, Linux gateway toggle,
//! localhost warning + one-click `0.0.0.0` bind toggle, and local copy `✓` confirmation.

use super::*;
use std::cell::Cell;

thread_local! {
    static DOCKER_TEST_LANG: Cell<Lang> = const { Cell::new(Lang::Zh) };
}

#[component]
fn ConnectDockerHarness() -> impl IntoElement {
    let lang = DOCKER_TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls_at("connect-docker", "127.0.0.1:9988", 9988);
    controls.hub.set_proxy_auth("ali:p@ss");
    let listen_all = signal(false);
    let proxy_auth = signal("ali:p@ss".to_string());
    let listen = signal("127.0.0.1:9988".to_string());
    let props = ConnectHubProps {
        controls,
        running: signal(false),
        listen,
        listen_all,
        proxy_auth,
        ca_ui: make_ca_signals(true),
        use_system_proxy: signal(false),
        adb_count: signal(0),
        tp_active: signal(false),
        tp_status: signal(crate::transparent_proxy::TransparentProxyStatus::default()),
        tp_apps: signal(Vec::new()),
        selected: signal(None),
        install_ca: Rc::new(|| {}),
        toggle_system_proxy: Rc::new(|| {}),
        qr_open: signal(false),
        pending_qr: signal(false),
    };
    let qr_mode = signal(0_u8);
    view()
        .w(px(760.0))
        .h(px(720.0))
        .flex_col()
        .child(connect_hub_popover_with_mode(props, qr_mode))
        .child(text(move || format!("LISTEN_ALL={}", listen_all.get())))
}

#[tokio::test]
async fn connect_hub_docker_snippets_warn_toggle_listen_all_and_copy_confirm_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        DOCKER_TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_reduced::<ConnectDockerHarness>(Size::new(px(760.0), px(720.0)));
        core.set_content_culling(false);
        core.set_task_runtime(tokio::runtime::Handle::current());

        assert!(tree.press_text(&mut core, t(lang, "接入", "Connect")));
        assert!(tree.press_text(
            &mut core,
            t(
                lang,
                "Docker 与容器（host.docker.internal）",
                "Docker & Containers (host.docker.internal)"
            )
        ));

        // Localhost warning and one-click 0.0.0.0 toggle appear initially.
        assert!(tree.has_text("LISTEN_ALL=false"));
        assert!(tree.has_text(t(
            lang,
            "当前仅监听本机，容器无法连接 host.docker.internal",
            "Localhost-only bind blocks container access via host.docker.internal"
        )));
        assert!(tree.press_text(
            &mut core,
            t(
                lang,
                "一键开启 0.0.0.0 容器监听",
                "Enable 0.0.0.0 for Containers"
            )
        ));
        assert!(tree.has_text("LISTEN_ALL=true"));
        assert!(tree.has_text(t(
            lang,
            "已监听 0.0.0.0，容器可通过 host.docker.internal 接入",
            "Listening on 0.0.0.0; host.docker.internal reachable"
        )));

        // Switch host gateway mode Linux -> macOS/Win and verify live snippet preview updates.
        assert!(tree.press_text(
            &mut core,
            t(lang, "Linux (+host-gateway)", "Linux (+host-gateway)")
        ));
        assert!(tree.has_text_containing("--add-host=host.docker.internal:host-gateway"));
        assert!(tree.has_text_containing("http://ali:p%40ss@host.docker.internal:9988"));

        // Click copy buttons -> preview switches and shows local ✓ confirmation.
        assert!(tree.press_text(&mut core, t(lang, "复制 Compose", "Copy Compose")));
        assert!(tree.has_text("✓ docker-compose.yml"));
        assert!(tree.has_text_containing("extra_hosts:"));

        assert!(tree.press_text(&mut core, t(lang, "复制 CA 信任", "Copy CA Trust")));
        assert!(tree.has_text(t(lang, "✓ CA 信任", "✓ CA Trust")));
        assert!(tree.has_text_containing("update-ca-certificates"));

        assert!(tree.press_text(&mut core, t(lang, "复制 docker run", "Copy docker run")));
        assert!(tree.has_text("✓ docker run"));

        // Switching to macOS / Win removes Linux-only host-gateway flag.
        assert!(tree.press_text(&mut core, t(lang, "macOS / Win", "macOS / Win")));
        assert!(!tree.has_text_containing("--add-host=host.docker.internal:host-gateway"));
    }
}
