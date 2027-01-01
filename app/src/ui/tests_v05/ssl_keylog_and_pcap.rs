use super::*;
use nsh_core::{EventKind, Size, ViewKind};
use std::cell::Cell;

struct TempDirCleanup(std::path::PathBuf);

impl Drop for TempDirCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

thread_local! {
    static TEST_LOCKED: Cell<bool> = const { Cell::new(false) };
    static TEST_LOCKED_PATH: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static TEST_CONTROLS: std::cell::RefCell<Option<Arc<Controls>>> = const { std::cell::RefCell::new(None) };
}

fn find_input_by_label(tree: &HeadlessTree, label: &str) -> nsh_core::NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| {
            tree.kinds.get(id) == Some(&ViewKind::Input)
                && tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label)
        })
        .unwrap_or_else(|| panic!("missing text input labeled `{label}`"))
}

#[component]
fn SecurityKeylogHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("security-keylog");
    let profiles = make_profiles();
    profiles.ssl_keylog_locked.set(TEST_LOCKED.with(Cell::get));
    if TEST_LOCKED.with(Cell::get) {
        let locked_path = TEST_LOCKED_PATH.with(|p| p.borrow().clone());
        controls
            .hub
            .configure_ssl_keylog(&locked_path, true)
            .unwrap();
        profiles.ssl_keylog_path.set(locked_path);
    }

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
    TEST_CONTROLS.with(|c| *c.borrow_mut() = Some(props.controls.clone()));
    view()
        .w(px(740.0))
        .h(px(640.0))
        .child(settings_security_tab(props, false))
        .child(text(move || {
            SharedString::from(format!("SIG_KEYLOG={}", profiles.ssl_keylog_path.get()))
        }))
}

#[component]
fn MoreExportHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("more-pcap");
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

fn assert_keylog_cycle_for_lang(
    lang: Lang,
    work_dir: &std::path::Path,
    keylog_file: &std::path::Path,
) {
    TEST_LANG.set(lang);
    TEST_LOCKED.set(false);
    let (mut core, mut tree) =
        mount_reduced::<SecurityKeylogHarness>(Size::new(px(740.0), px(640.0)));
    assert!(tree.has_text(t(
        lang,
        "TLS 密钥日志 (SSLKEYLOGFILE)",
        "TLS Key Log (SSLKEYLOGFILE)",
    )));
    assert!(tree.has_text(t(lang, "未启用", "Disabled")));

    let keylog_str = keylog_file.display().to_string();
    let a11y_label = t(lang, "TLS 密钥日志路径", "TLS key log path");
    let input_id = find_input_by_label(&tree, a11y_label);
    tree.set_input_text(
        &mut core,
        input_id,
        EventKind::ChangeText,
        &format!("{keylog_str}.tmp"),
        1,
    );
    assert!(tree.has_text(t(lang, "应用", "Apply")));
    assert!(tree.press_text(&mut core, t(lang, "还原", "Reset")));
    assert!(!tree.has_text(t(lang, "应用", "Apply")));

    let input_id = find_input_by_label(&tree, a11y_label);
    tree.set_input_text(&mut core, input_id, EventKind::ChangeText, &keylog_str, 2);
    assert!(tree.press_text(&mut core, t(lang, "应用", "Apply")));

    let controls = TEST_CONTROLS.with(|c| c.borrow().clone()).unwrap();
    assert_eq!(controls.hub.ssl_keylog_path(), keylog_str);
    assert!(tree.has_text(&format!("SIG_KEYLOG={keylog_str}")));
    assert!(tree.has_text(t(lang, "已启用", "Active")));

    assert!(tree.press_text(&mut core, t(lang, "清空", "Clear")));
    assert_eq!(controls.hub.ssl_keylog_path(), keylog_str);
    assert!(tree.press_text(&mut core, t(lang, "确认清空？", "Confirm?")));
    assert_eq!(controls.hub.ssl_keylog_path(), "");
    assert!(tree.has_text("SIG_KEYLOG="));
    assert!(tree.has_text(t(lang, "未启用", "Disabled")));

    let dir_str = work_dir.display().to_string();
    let input_id = find_input_by_label(&tree, a11y_label);
    tree.set_input_text(&mut core, input_id, EventKind::ChangeText, &dir_str, 3);
    assert!(tree.press_text(&mut core, t(lang, "应用", "Apply")));
    assert_eq!(controls.hub.ssl_keylog_path(), "");
    assert!(matches!(
        *controls.status.lock().unwrap(),
        StatusMsg::PrefUnsaved {
            name: PrefName::SslKeylog,
            ..
        }
    ));

    TEST_LOCKED.set(true);
    TEST_LOCKED_PATH.with(|p| *p.borrow_mut() = keylog_str.clone());
    let (_core_locked, locked_tree) =
        mount_reduced::<SecurityKeylogHarness>(Size::new(px(740.0), px(640.0)));
    assert!(locked_tree.has_text(t(lang, "已锁定 · 已启用", "Locked · Active")));
    assert!(locked_tree.has_text(&keylog_str));
    assert!(!locked_tree.has_text(t(lang, "应用", "Apply")));
    assert!(!locked_tree.has_text(t(lang, "清空", "Clear")));
}

#[test]
fn settings_security_tls_keylog_applies_resets_clears_and_respects_lock_zh_en() {
    let work_dir =
        std::env::temp_dir().join(format!("zniff-ui-keylog-test-{}", std::process::id()));
    let _cleanup = TempDirCleanup(work_dir.clone());
    let _ = std::fs::remove_dir_all(&work_dir);
    std::fs::create_dir_all(&work_dir).unwrap();
    let keylog_file = work_dir.join("session.keys");

    for lang in [Lang::Zh, Lang::En] {
        assert_keylog_cycle_for_lang(lang, &work_dir, &keylog_file);
    }
}

#[test]
fn more_menu_exposes_pcap_export_pill_in_zh_and_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (_core, tree) = mount_reduced::<MoreExportHarness>(Size::new(px(360.0), px(720.0)));
        assert!(tree.has_text("HAR"));
        assert!(tree.has_text("PCAP"));
        assert!(tree.has_text("HTML"));
    }
}
