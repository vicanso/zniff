//! Headless UI tests for the Connect Hub Runtime CA & Proxy Env snippets card.

use super::*;
use std::cell::RefCell;

thread_local! {
    static TEST_PROXY_AUTH: RefCell<String> = const { RefCell::new(String::new()) };
    static LAST_CA_DIR: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}

struct CaDirGuard;

impl Drop for CaDirGuard {
    fn drop(&mut self) {
        LAST_CA_DIR.with(|slot| {
            if let Some(dir) = slot.borrow_mut().take() {
                let _ = std::fs::remove_dir_all(dir);
            }
        });
    }
}

#[component]
#[allow(non_snake_case)]
fn ConnectRuntimeHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let auth = TEST_PROXY_AUTH.with(|s| s.borrow().clone());
    let (_appearance, _catalog) = provide_base_contexts(lang);
    let controls = make_controls_at("connect-runtime", "127.0.0.1:8877", 8877);
    LAST_CA_DIR.with(|slot| {
        *slot.borrow_mut() = Some(controls.hub.ca.dir().to_path_buf());
    });

    let props = ConnectHubProps {
        controls,
        running: signal(true),
        listen: signal("127.0.0.1:8877".to_string()),
        listen_all: signal(false),
        proxy_auth: signal(auth),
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
    view()
        .w_full()
        .h_full()
        .child(connect_hub_popover_with_mode(props, signal(0)))
}

#[tokio::test]
async fn connect_hub_runtime_ca_env_tabs_switch_preview_auth_and_copy_confirm_zh_en() {
    for (lang, auth) in [(Lang::Zh, ""), (Lang::En, "alice:s3cr@t")] {
        let _dir_guard = CaDirGuard;
        TEST_LANG.with(|cell| cell.set(lang));
        TEST_PROXY_AUTH.with(|slot| *slot.borrow_mut() = auth.to_string());

        let (mut core, mut tree) =
            mount_reduced::<ConnectRuntimeHarness>(Size::new(px(760.0), px(720.0)));
        core.set_content_culling(false);
        core.set_task_runtime(tokio::runtime::Handle::current());

        assert!(tree.press_text(&mut core, t(lang, "接入", "Connect")));
        assert!(tree.press_text(
            &mut core,
            t(lang, "语言运行时 CA 与代理变量", "Runtime CA & Proxy Env")
        ));

        // Initial JVM tab shows truststore flags + Gradle/Maven exports.
        assert!(tree.has_text_containing("export JAVA_TOOL_OPTIONS="));
        assert!(tree.has_text_containing("export GRADLE_OPTS="));
        assert!(tree.has_text_containing("export MAVEN_OPTS="));
        assert!(tree.has_text_containing("zniff-jvm-truststore.p12"));
        assert!(tree.has_text_containing("-Djavax.net.ssl.trustStorePassword=changeit"));
        assert!(tree.has_text_containing("-Djavax.net.ssl.trustStoreType=PKCS12"));
        if !auth.is_empty() {
            assert!(tree.has_text_containing("http://alice:s3cr%40t@127.0.0.1:8877"));
        }

        // Clicking Copy shows ✓ feedback and materializes a valid PKCS#12 truststore on disk.
        let copy_jvm = format!("{} JVM {}", t(lang, "复制", "Copy"), t(lang, "变量", "Env"));
        assert!(tree.press_text(&mut core, &copy_jvm));
        let copied_label = format!("✓ {}", t(lang, "已复制", "Copied"));
        assert!(tree.has_text(&copied_label));

        let ts_path = LAST_CA_DIR.with(|slot| {
            slot.borrow()
                .as_ref()
                .unwrap()
                .join(crate::jvm_trust::TRUSTSTORE_FILENAME)
        });
        assert!(ts_path.is_file());
        let p12_bytes = std::fs::read(&ts_path).expect("read generated p12");
        let certs = zniff_core::ca::verify_truststore_p12(
            &p12_bytes,
            crate::jvm_trust::TRUSTSTORE_PASSWORD,
        )
        .expect("verify generated p12");
        assert_eq!(certs.len(), 1);

        // A -> B transition while ✓ Copied is active resets copy feedback cleanly for Python.
        assert!(tree.press_text(&mut core, "Python"));
        assert!(!tree.has_text(&copied_label));
        let copy_py = format!(
            "{} Python {}",
            t(lang, "复制", "Copy"),
            t(lang, "变量", "Env")
        );
        assert!(tree.has_text(&copy_py));
        assert!(tree.has_text_containing("export PIP_CERT="));
        assert!(tree.has_text_containing("export REQUESTS_CA_BUNDLE="));
        assert!(tree.has_text_containing("export SSL_CERT_FILE="));

        // Node / Bun / Deno tab.
        assert!(tree.press_text(&mut core, "Node"));
        assert!(tree.has_text_containing("export NODE_EXTRA_CA_CERTS="));
        assert!(tree.has_text_containing("export NODE_USE_ENV_PROXY=1"));
        assert!(tree.has_text_containing("export DENO_CERT="));

        // Go / Ruby / Git tab.
        assert!(tree.press_text(&mut core, "Go"));
        assert!(tree.has_text_containing("export GIT_SSL_CAINFO="));
        assert!(tree.has_text_containing("export CURL_CA_BUNDLE="));

        // cURL tab.
        assert!(tree.press_text(&mut core, "cURL"));
        assert!(tree.has_text_containing("export http_proxy="));
        assert!(tree.has_text_containing("export https_proxy="));
        assert!(tree.has_text_containing("export all_proxy="));
        assert!(tree.has_text_containing("export CURL_CA_BUNDLE="));

        // Switching back to JVM does not resurrect stale ✓ Copied indicator.
        assert!(tree.press_text(&mut core, "JVM"));
        assert!(!tree.has_text(&copied_label));
        assert!(tree.has_text(&copy_jvm));
    }
}
