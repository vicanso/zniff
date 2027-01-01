//! Headless UI tests for Connect Hub "Launch App with Proxy" and Windows/desktop
//! Transparent Proxy prerequisite & target UI states.

use super::*;
use nsh_core::{EventKind, ViewKind};
use std::cell::RefCell;
use std::path::PathBuf;

thread_local! {
    static LAUNCH_TEST_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    static LAUNCH_CLEANUP_DIRS: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

struct TempDirsGuard;

impl Drop for TempDirsGuard {
    fn drop(&mut self) {
        LAUNCH_TEST_CONTROLS.with(|slot| {
            *slot.borrow_mut() = None;
        });
        LAUNCH_CLEANUP_DIRS.with(|slot| {
            for dir in slot.borrow_mut().drain(..) {
                let _ = std::fs::remove_dir_all(dir);
            }
        });
    }
}

#[component]
#[allow(non_snake_case)]
fn ConnectAppLauncherHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let (_appearance, _catalog) = provide_base_contexts(lang);
    let controls = make_controls_at("connect-app-launch", "127.0.0.1:19222", 19222);
    *controls.running.lock().unwrap() = true;
    *controls.listen_port.lock().unwrap() = 19222;
    let ca_dir = controls.hub.ca.dir().to_path_buf();
    std::fs::create_dir_all(&ca_dir).unwrap();
    LAUNCH_CLEANUP_DIRS.with(|slot| slot.borrow_mut().push(ca_dir));
    LAUNCH_TEST_CONTROLS.with(|slot| *slot.borrow_mut() = Some(controls.clone()));

    let props = ConnectHubProps {
        controls,
        running: signal(true),
        listen: signal("127.0.0.1:19222".to_string()),
        listen_all: signal(false),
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
        qr_open: signal(false),
        pending_qr: signal(false),
    };
    view()
        .w_full()
        .h_full()
        .child(connect_hub_popover_with_mode(props, signal(0)))
}

#[component]
#[allow(non_snake_case)]
fn WinTpPrereqHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    let (_appearance, _catalog) = provide_base_contexts(lang);
    let controls = make_controls("tp-win-prereq");
    let tp_status = signal(crate::transparent_proxy::TransparentProxyStatus {
        embedded: true,
        in_applications: false,
        state: crate::transparent_proxy::TpState::Idle,
        active: false,
        error: String::new(),
        passwordless_ready: false,
        setcap_command: String::new(),
    });
    let tp_apps = signal(vec![
        crate::transparent_proxy::RunningApp {
            name: "Google Chrome".into(),
            bundle_id: String::new(),
            exec_name: "chrome.exe".into(),
        },
        crate::transparent_proxy::RunningApp {
            name: "curl".into(),
            bundle_id: String::new(),
            exec_name: "curl.exe".into(),
        },
    ]);
    view()
        .w(px(520.0))
        .h(px(640.0))
        .child(transparent_proxy_card(
            controls,
            tp_status,
            tp_apps,
            signal(true),
        ))
}

#[tokio::test]
async fn connect_hub_app_launcher_validates_switches_a_to_b_and_launches_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        let _guard = TempDirsGuard;
        TEST_LANG.with(|cell| cell.set(lang));

        let script_dir = std::env::temp_dir().join(format!(
            "zniff-v05-appbin-{}-{:?}",
            std::process::id(),
            lang
        ));
        std::fs::create_dir_all(&script_dir).unwrap();
        let (dummy_name, dummy_body) = if cfg!(windows) {
            ("my-dummy-app.cmd", "@echo off\r\nexit /b 0\r\n")
        } else {
            ("my-dummy-app", "#!/bin/sh\nexit 0\n")
        };
        let dummy_bin = script_dir.join(dummy_name);
        std::fs::write(&dummy_bin, dummy_body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dummy_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        LAUNCH_CLEANUP_DIRS.with(|slot| slot.borrow_mut().push(script_dir));

        let (mut core, mut tree) =
            mount_reduced::<ConnectAppLauncherHarness>(Size::new(px(760.0), px(720.0)));
        core.set_content_culling(false);
        core.set_task_runtime(tokio::runtime::Handle::current());

        assert!(tree.press_text(&mut core, t(lang, "接入", "Connect")));
        assert!(tree.press_text(&mut core, t(lang, "启动应用抓包", "Launch App with Proxy")));
        assert!(tree.has_text(t(lang, "选择应用…", "Browse…")));
        assert!(tree.has_text(t(lang, "启动抓包", "Launch")));

        let input_label = t(lang, "目标应用路径", "Target application path");
        let input_id = tree
            .live_node_ids()
            .into_iter()
            .find(|id| {
                tree.kinds.get(id) == Some(&ViewKind::Input)
                    && tree.labels.get(id).and_then(|l| l.as_deref()) == Some(input_label)
            })
            .expect("app launcher input mounted");

        // Dirty path A: nonexistent path keeps popover open and shows localized inline error.
        tree.set_input_text(
            &mut core,
            input_id,
            EventKind::ChangeText,
            "/nonexistent/zniff-missing-app",
            1,
        );
        assert!(tree.press_text(&mut core, t(lang, "启动抓包", "Launch")));
        let expected_err = t(lang, "目标应用不存在", "Application not found");
        assert!(tree.has_text_containing(expected_err));
        assert!(tree.has_text_containing("zniff-missing-app"));
        assert!(tree.has_text(t(lang, "启动抓包", "Launch")));

        // Clearing back to empty clears the stale inline error banner unconditionally.
        tree.set_input_text(&mut core, input_id, EventKind::ChangeText, "", 2);
        assert!(!tree.has_text_containing(expected_err));
        assert!(!tree.has_text_containing("zniff-missing-app"));

        // A -> B transition: entering valid path keeps validation clean.
        let bin_str = dummy_bin.to_string_lossy().into_owned();
        tree.set_input_text(&mut core, input_id, EventKind::ChangeText, &bin_str, 3);
        assert!(!tree.has_text_containing(expected_err));

        // Clicking Launch spawns app and reports StatusMsg::AppLaunched.
        assert!(tree.press_text(&mut core, t(lang, "启动抓包", "Launch")));
        let controls = LAUNCH_TEST_CONTROLS
            .with(|slot| slot.borrow().clone())
            .expect("controls captured");
        let mut launched = false;
        for _ in 0..40 {
            if matches!(
                *controls.status.lock().unwrap(),
                StatusMsg::AppLaunched { ref name, port: 19222 } if name == "my-dummy-app"
            ) {
                launched = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(
            launched,
            "expected AppLaunched status, got {:?}",
            *controls.status.lock().unwrap()
        );
    }
}

#[test]
fn transparent_proxy_card_renders_prereq_guidance_and_running_apps_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.with(|cell| cell.set(lang));
        let (mut core, mut tree) =
            mount_reduced::<WinTpPrereqHarness>(Size::new(px(520.0), px(640.0)));
        core.set_content_culling(false);

        assert!(tree.has_text(t(lang, "透明按进程抓包", "Transparent Proxy")));
        assert!(tree.press_text(&mut core, t(lang, "透明按进程抓包", "Transparent Proxy")));
        assert!(tree.has_text(t(lang, "拦截范围", "Capture Scope")));
        assert!(tree.has_text("Google Chrome"));
        assert!(tree.has_text("curl"));
    }
}
