use super::*;
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, NodeId, PressEvent, ViewKind};
use std::cell::Cell;
#[tokio::test]
async fn scripts_dir_init_outdated_legacy_banner_and_synced_in_ui_zh_en() {
    thread_local! {
        static INIT_CONTROLS: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
    }

    #[component]
    fn ScriptsInitHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("scripts-init-ui");
        let hooks_dir = controls.hub.ca.dir().join("hooks");
        std::fs::create_dir_all(&hooks_dir).unwrap();
        std::fs::write(hooks_dir.join("legacy.tsx"), "// legacy hook file").unwrap();

        let scripts_ui = init_scripts_ui_state();
        provide_context(scripts_ui);
        INIT_CONTROLS.with(|slot| *slot.borrow_mut() = Some(controls.clone()));
        view()
            .w(px(400.0))
            .h(px(720.0))
            .child(scripts_list_pane(scripts_ui, controls))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ScriptsInitHarness>(Size::new(px(400.0), px(720.0)));
        let controls = INIT_CONTROLS.with(|slot| slot.borrow().clone().unwrap());
        let data_dir = controls.hub.ca.dir().to_path_buf();
        let _cleanup = TempCleanup(data_dir.clone());

        // Starts uninitialized AND displays non-blocking legacy hooks/ migration banner.
        assert!(tree.has_text(t(lang, "未初始化", "Not initialized")));
        assert!(tree.has_text(t(lang, "0 个脚本", "0 scripts")));
        assert!(tree.has_text(t(lang, "初始化目录", "Init dir")));
        assert!(tree.has_text(t(
            lang,
            "检测到旧版 hooks/ 目录（已忽略）",
            "Legacy hooks/ directory detected (ignored)",
        )));
        assert!(!data_dir.join("scripts").join("zniff-script.d.ts").exists());

        // Click Init dir -> writes zniff-script.d.ts and flips badge + action live.
        assert!(tree.press_text(&mut core, t(lang, "初始化目录", "Init dir")));
        assert!(data_dir.join("scripts").join("zniff-script.d.ts").is_file());
        assert!(tree.has_text(t(lang, "✓ 已初始化", "✓ Initialized")));
        assert!(tree.has_text(t(lang, "同步类型", "Sync types")));

        // Copy path button shows light confirmation feedback.
        assert!(tree.press_text(&mut core, t(lang, "复制路径", "Copy path")));
        assert!(tree.has_text(t(lang, "✓ 已复制", "✓ Copied")));

        // Outdated d.ts + disk-only script -> Reload flips status to outdated & shows inferred role.
        std::fs::write(
            data_dir.join("scripts").join("zniff-script.d.ts"),
            "// stale",
        )
        .unwrap();
        std::fs::write(
            data_dir.join("scripts").join("extra.tsx"),
            crate::script_spec::default_script_template("extra"),
        )
        .unwrap();
        assert!(tree.press_text(&mut core, t(lang, "刷新", "Reload")));
        assert!(tree.has_text(t(lang, "类型需更新", "Types outdated")));
        assert!(tree.has_text(t(lang, "1 个脚本", "1 scripts")));
        assert!(tree.has_text(t(lang, "更新类型", "Update types")));

        // Click Update types -> restores initialized state with ZNIFF_SCRIPT_DTS.
        assert!(tree.press_text(&mut core, t(lang, "更新类型", "Update types")));
        assert!(tree.has_text(t(lang, "✓ 已初始化", "✓ Initialized")));
        assert_eq!(
            std::fs::read_to_string(data_dir.join("scripts").join("zniff-script.d.ts")).unwrap(),
            crate::script_dts::ZNIFF_SCRIPT_DTS
        );
    }
}

const ALPHA_TSX: &str = r#"import type { RequestContext, ActionContext } from "zniff/script";
export const meta = {
  name: "Alpha Script",
  match: "api.vicanso.dev",
  timeoutMs: 90,
};
export function onRequest(ctx: RequestContext) {
  return { comment: "alpha" };
}
export function onAction(ctx: ActionContext) {
  return { summary: "alpha ran" };
}
"#;

const BETA_TSX: &str = r#"import type { InspectContext } from "zniff/script";
import { Badge } from "zniff/script";
export const meta = {
  name: "Beta Inspector",
  match: "*.vicanso.dev",
};
export function inspect(ctx: InspectContext) {
  return { overview: { view: <Badge tone="ok">BETA</Badge> } };
}
"#;

thread_local! {
    static SCRIPTS_TEST_CTX: RefCell<Option<(Arc<Controls>, ScriptsUiState)>> =
        const { RefCell::new(None) };
}

fn press_last_matching_text(
    tree: &mut HeadlessTree,
    core: &mut Core<ApproxTextEngine>,
    needle: &str,
) -> bool {
    let matches: Vec<NodeId> = tree
        .live_node_ids()
        .into_iter()
        .filter(|id| tree.texts.get(id).is_some_and(|s| s == needle))
        .collect();
    let Some(&target) = matches.last() else {
        return false;
    };
    let mut cur = match tree.parent.get(&target).copied() {
        Some(p) => p,
        None => return false,
    };
    for _ in 0..3 {
        core.component_event(
            cur,
            EventKind::Press,
            &EventPayload::Press(PressEvent::default()),
        );
        if tree.pump(core) {
            return true;
        }
        let Some(&next) = tree.parent.get(&cur) else {
            break;
        };
        cur = next;
    }
    true
}

fn setup_scripts_split_controls() -> Arc<Controls> {
    let controls = make_controls("scripts-split-ui");
    let dir = controls.hub.ca.dir().to_path_buf();
    crate::script_store::save_script_file(&dir, "alpha.tsx", ALPHA_TSX).unwrap();
    crate::script_store::save_script_file(&dir, "beta.tsx", BETA_TSX).unwrap();

    let circuit_key = crate::script_store::script_circuit_key(
        &crate::script_store::scripts_dir(&dir).join("alpha.tsx"),
    );
    for _ in 0..3 {
        crate::script_worker::record_hook_eval_outcome(&circuit_key, true);
    }
    controls.hub.set_scripts(&[
        crate::script_spec::ScriptConfig {
            id: "alpha".into(),
            enabled: true,
            vars: std::collections::BTreeMap::from([("env".into(), "staging".into())]),
        },
        crate::script_spec::ScriptConfig {
            id: "beta".into(),
            enabled: true,
            vars: std::collections::BTreeMap::new(),
        },
    ]);
    controls
}

#[component]
fn ScriptsSplitHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    provide_mono_font(false);
    let controls = setup_scripts_split_controls();
    let scripts_ui = init_scripts_ui_state();
    provide_context(scripts_ui);
    SCRIPTS_TEST_CTX.with(|slot| *slot.borrow_mut() = Some((controls.clone(), scripts_ui)));

    let profiles = make_profiles();
    let editor_ctx = ScriptsEditorCtx {
        state: scripts_ui,
        controls: controls.clone(),
        filter: profiles.filter,
        selected_flow: signal(None),
        narrow_web: false,
    };
    let toggle_controls = controls.clone();
    view()
        .w(px(1040.0))
        .h(px(720.0))
        .flex_col()
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex_row()
                .child(view().w(px(336.0)).h_full().child(scripts_list_pane(
                    scripts_ui,
                    controls,
                )))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .child(scripts_editor_pane(editor_ctx)),
                ),
        )
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .on_press(move || {
                    scripts_ui.draft_id.set("alpha-dirty".into());
                    scripts_ui.draft_vars_text.set("BAD_LINE".into());
                    scripts_ui.draft_source.set("export function broken(".into());
                })
                .child(text("DIRTY_ALPHA")),
        )
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .on_press(move || {
                    scripts_ui
                        .draft_source
                        .update(|src| src.push_str("\n// reactive edit\n"));
                })
                .child(text("DIRTY_VALID_SOURCE")),
        )
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .on_press(move || {
                    let next_enabled = !scripts_ui.draft_enabled.get_untracked();
                    toggle_script_enabled_action(
                        scripts_ui,
                        toggle_controls.clone(),
                        "alpha".into(),
                        next_enabled,
                    );
                })
                .child(text("TOGGLE_ALPHA_SWITCH")),
        )
        .child(text(move || {
            format!(
                "SCRIPTS_HUD|sel={:?}|orig={:?}|id={}|enabled={}|vars_open={}|rev={}|err={}|val={}|del={}|src_dirty={}|roles={}",
                scripts_ui.selected.get(),
                scripts_ui.editing_original_id.get(),
                scripts_ui.draft_id.get(),
                scripts_ui.draft_enabled.get(),
                scripts_ui.vars_open.get(),
                scripts_ui.editor_reset_rev.get(),
                scripts_ui.action_error.with(Option::is_some),
                scripts_ui.validation_status.with(Option::is_some),
                scripts_ui.delete_confirm.with(Option::is_some),
                scripts_ui.draft_source.with(|s| s.contains("broken(")),
                scripts_ui.inferred_roles.with(Vec::len),
            )
        }))
}

#[tokio::test]
async fn scripts_window_dirty_a_to_b_a_to_a_prime_toggle_circuit_and_delete_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        let _gate = crate::script_worker::test_gate::read_permit();
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ScriptsSplitHarness>(Size::new(px(1040.0), px(720.0)));
        let (controls, _) = SCRIPTS_TEST_CTX.with(|slot| slot.borrow().clone().unwrap());
        let dir = controls.hub.ca.dir().to_path_buf();
        let _cleanup = TempCleanup(dir.clone());

        // 1. Inferred roles, match preview, and circuit breaker appear without manual stage checkboxes.
        assert!(tree.has_text(t(lang, "改包器", "Interceptor")));
        assert!(tree.has_text(t(lang, "动作", "Action")));
        assert!(tree.has_text(t(lang, "解析器", "Inspector")));
        assert!(tree.has_text(t(lang, "已熔断", "Circuit tripped")));
        assert!(tree.has_text(t(lang, "运行", "Run Action")));

        // Reset circuit clears tripped state on alpha.
        assert!(tree.press_text(&mut core, t(lang, "重置", "Reset")));
        assert!(!tree.has_text(t(lang, "已熔断", "Circuit tripped")));

        // 2. Vars section starts collapsed; expand it, dirty Alpha, and trigger validation/save errors + delete confirm.
        assert!(!tree.has_text(t(lang, "未保存", "Unsaved")));
        assert!(
            tree.has_text_containing(
                "|orig=Some(\"alpha\")|id=alpha|enabled=true|vars_open=false|"
            )
        );
        assert!(tree.press_text(&mut core, t(lang, "环境变量（Vars）", "Variables (Vars)")));
        assert!(tree.has_text_containing("|vars_open=true|"));
        assert!(tree.press_text(&mut core, "DIRTY_ALPHA"));
        assert!(tree.has_text(t(lang, "未保存", "Unsaved")));

        // A -> A' same-object toggle & Reload MUST preserve unsaved source, vars_open, and editor_reset_rev!
        let rev_before_refresh = controls.hub.scripts().len();
        assert_eq!(rev_before_refresh, 2);
        assert!(tree.press_text(&mut core, "TOGGLE_ALPHA_SWITCH"));
        assert!(tree.has_text(t(lang, "已停用", "Disabled")));
        assert!(tree.has_text_containing("|id=alpha-dirty|enabled=false|vars_open=true|rev=1|"));
        assert!(tree.has_text_containing("|src_dirty=true|"));

        assert!(tree.press_text(&mut core, t(lang, "刷新", "Reload")));
        assert!(tree.has_text_containing("|id=alpha-dirty|enabled=false|vars_open=true|rev=1|"));
        assert!(tree.has_text_containing("|src_dirty=true|"));

        // Trigger validation + save error + arm 2-step delete on dirty Alpha.
        assert!(tree.press_text(&mut core, t(lang, "校验", "Validate")));
        assert!(tree.has_text_containing("|val=true|"));
        assert!(tree.press_text(&mut core, t(lang, "保存", "Save")));
        assert!(tree.has_text_containing("|err=true|"));
        assert!(press_last_matching_text(
            &mut tree,
            &mut core,
            t(lang, "删除", "Delete"),
        ));
        assert!(tree.has_text(t(lang, "再次点击确认删除", "Confirm delete")));
        assert!(tree.has_text_containing("|del=true|"));

        // 3. A -> B transition (clicking Beta Inspector row): resets dirty draft, vars_open, errors, delete_confirm, bumps rev!
        assert!(tree.press_text(&mut core, "Beta Inspector"));
        assert!(!tree.has_text(t(lang, "未保存", "Unsaved")));
        assert!(!tree.has_text(t(lang, "再次点击确认删除", "Confirm delete")));
        assert!(tree.has_text_containing(
            "|orig=Some(\"beta\")|id=beta|enabled=true|vars_open=false|rev=2|err=false|val=false|del=false|src_dirty=false|roles=1"
        ));

        // 4. B -> + New Script -> Validate -> edit source -> reactive Unsaved -> Save clears Unsaved -> 2-step Delete cleanly removes created script.
        assert!(tree.press_text(&mut core, t(lang, "+ 新建脚本", "+ New Script")));
        assert!(!tree.has_text(t(lang, "未保存", "Unsaved")));
        assert!(tree.has_text_containing(
            "|orig=None|id=custom-script|enabled=true|vars_open=false|rev=3|err=false|val=false|del=false|"
        ));
        assert!(tree.press_text(&mut core, "DIRTY_VALID_SOURCE"));
        assert!(tree.has_text(t(lang, "未保存", "Unsaved")));
        assert!(tree.press_text(&mut core, t(lang, "校验", "Validate")));
        assert!(tree.has_text_containing(t(lang, "✓ 编译通过", "✓ Compiled")));
        assert!(tree.press_text(&mut core, t(lang, "保存", "Save")));
        assert!(!tree.has_text(t(lang, "未保存", "Unsaved")));
        assert!(dir.join("scripts").join("custom-script.tsx").is_file());
        assert_eq!(controls.hub.scripts().len(), 3);

        assert!(press_last_matching_text(
            &mut tree,
            &mut core,
            t(lang, "删除", "Delete"),
        ));
        assert!(tree.has_text(t(lang, "再次点击确认删除", "Confirm delete")));
        assert!(tree.press_text(&mut core, t(lang, "再次点击确认删除", "Confirm delete")));
        assert!(!dir.join("scripts").join("custom-script.tsx").exists());
        assert_eq!(controls.hub.scripts().len(), 2);
    }
}

#[tokio::test]
async fn scripts_entries_and_escape_close_sync_without_rules_button_zh_en() {
    thread_local! {
        static ENTRY_DIR: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    }

    #[component]
    fn ScriptsEntryHarness() -> impl IntoElement {
        let lang = TEST_LANG.with(Cell::get);
        provide_base_contexts(lang);
        let controls = make_controls("scripts-entries");
        ENTRY_DIR.with(|slot| *slot.borrow_mut() = Some(controls.hub.ca.dir().to_path_buf()));
        let profiles = make_profiles();
        let scripts_ui = init_scripts_ui_state();
        provide_context(scripts_ui);

        bind_escape_while(
            move || profiles.scripts_open.get(),
            nsh_core::keymap::When::Auto,
            move || close_scripts_window(scripts_ui, profiles),
        );

        view()
            .w(px(780.0))
            .h(px(800.0))
            .flex_col()
            .child(toolbar_scripts_button(profiles, controls.clone()))
            .child(rules_panel(profiles, controls.clone(), make_rule_draft()))
            .child(more_menu(
                signal(true),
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
            .child(when(
                move || profiles.scripts_open.get(),
                move || {
                    dialog()
                        .animation(nsh_core::ModalAnimation::None)
                        .close_on_escape(false)
                        .child(
                            ui_modal_card()
                                .child(ui_modal_close_button(move || {
                                    close_scripts_window(scripts_ui, profiles);
                                }))
                                .child(text("SCRIPTS_DIALOG_ACTIVE")),
                        )
                },
            ))
            .child(text(move || {
                format!(
                    "ENTRY_HUD|scripts_open={}|settings_open={}",
                    profiles.scripts_open.get(),
                    profiles.settings_open.get(),
                )
            }))
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) = mount::<ScriptsEntryHarness>(Size::new(px(1040.0), px(800.0)));
        let _cleanup = TempCleanup(ENTRY_DIR.with(|slot| slot.borrow().clone().unwrap()));

        // Rules popover has no Scripts/Hooks jump button.
        assert!(!tree.has_text(t(lang, "脚本勾子", "Hooks")));
        assert!(!tree.has_text(t(lang, "脚本勾子…", "Script Hooks…")));

        // Toolbar Scripts button opens Scripts and Esc closes cleanly via bind_escape_while.
        assert!(tree.press_text(&mut core, t(lang, "脚本", "Scripts")));
        assert!(tree.has_text("ENTRY_HUD|scripts_open=true|settings_open=false"));
        assert!(tree.has_text("SCRIPTS_DIALOG_ACTIVE"));
        assert!(tree.press_escape(&mut core, false));
        assert!(tree.has_text("ENTRY_HUD|scripts_open=false|settings_open=false"));
        assert!(!tree.has_text("SCRIPTS_DIALOG_ACTIVE"));

        // More menu Scripts… item also opens Scripts cleanly (not Settings).
        assert!(tree.press_text(&mut core, t(lang, "脚本…", "Scripts…")));
        assert!(tree.has_text("ENTRY_HUD|scripts_open=true|settings_open=false"));
    }
}

thread_local! {
    static SYNC_PREVIEW_CTX: RefCell<Option<Arc<Controls>>> = const { RefCell::new(None) };
}

const INSPECT_ONLY_JOSE_TSX: &str = r#"import type { InspectContext } from "zniff/script";
import { Badge, Code, Section } from "zniff/script";

export const meta = {
  name: "JOSE Decrypt",
  match: "*.vicanso.dev",
};

export function inspect(ctx: InspectContext) {
  const enc = ctx.res.header("x-content-encrypted");
  if (!enc || enc.trim().toLowerCase() !== "true") return;
  const raw = JSON.parse(ctx.res.text());
  const plain = JSON.stringify({ decoded: true, protected: raw.protected, host: ctx.host }, null, 2);
  return {
    response: {
      view: (
        <Section title="JOSE 解密明文">
          <Badge tone="ok">A256GCM</Badge>
          <Code language="json">{plain}</Code>
        </Section>
      ),
    },
  };
}
"#;

fn setup_jose_decrypt_flow(lang: Lang) -> (Arc<Controls>, u64) {
    let controls = make_controls(if lang == Lang::En {
        "inspect-jose-en"
    } else {
        "inspect-jose-zh"
    });
    let scripts_dir = controls.hub.ca.dir().join("scripts");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    std::fs::write(scripts_dir.join("jose-decrypt.tsx"), INSPECT_ONLY_JOSE_TSX).unwrap();
    controls
        .hub
        .set_scripts(&[crate::script_spec::ScriptConfig {
            id: "jose-decrypt".into(),
            enabled: true,
            vars: std::collections::BTreeMap::new(),
        }]);
    controls.hub.set_rules("");
    controls.hub.set_rules_enabled(false);

    let flow_id = controls.hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "GET".into(),
        host: "t1.vicanso.dev".into(),
        path: "/v1/profile/me".into(),
        url: "https://t1.vicanso.dev/v1/profile/me".into(),
        request_headers: vec![],
    });
    controls.hub.set_response_for_test(
        flow_id,
        200,
        vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Content-Encrypted".into(), "true".into()),
        ],
    );
    let wire_body: &[u8] = if lang == Lang::En {
        br#"{"protected":"HDR_B64_EN_2","iv":"IV","ciphertext":"CT","tag":"TAG"}"#
    } else {
        br#"{"protected":"HDR_B64_ZH","iv":"IV","ciphertext":"CT","tag":"TAG"}"#
    };
    controls.hub.append_body_bytes_for_test(
        flow_id,
        crate::session::Direction::Response,
        wire_body,
    );
    controls.hub.mark_finished(flow_id);
    (controls, flow_id)
}

#[component]
fn PreviewSyncHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let (controls, flow_id) = setup_jose_decrypt_flow(lang);
    SYNC_PREVIEW_CTX.with(|slot| {
        *slot.borrow_mut() = Some(controls.clone());
    });

    let profiles = make_profiles();
    let shown = make_shown("", Some(200), "");
    let selected = signal(Some(flow_id));
    let inspect_ctx =
        InspectActionCtx::for_inspector(selected, profiles.filter, Some(profiles.filter_enabled));
    let pub_controls = controls;
    let pub_shown = shown;

    view()
        .w(px(900.0))
        .h(px(1100.0))
        .flex_col()
        .child(
            ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                .on_press(move || {
                    publish_detail_for_controls(
                        &pub_shown,
                        &pub_controls,
                        Some(flow_id),
                        lang,
                        None,
                    );
                })
                .child(text("PUBLISH_FLOW")),
        )
        .child(inspect_preview_cards_with_actions(
            shown.inspect_res_cards,
            inspect_ctx,
        ))
        .child(text(move || {
            format!(
                "SYNC_HUD|cards={}|orig_has_ct={}",
                shown.inspect_res_cards.with(Vec::len),
                shown.response_body.get().contains("\"CT\""),
            )
        }))
}

#[tokio::test]
async fn script_inspect_renders_jose_card_in_response_slot_with_code_and_tree_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let size = Size::new(px(900.0), px(1100.0));
        let (mut core, mut tree) = mount_env::<PreviewSyncHarness>(size, Some(desktop_env(size)));
        let controls = SYNC_PREVIEW_CTX.with(|slot| slot.borrow().clone().unwrap());
        let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());

        // Publish detail on t1.vicanso.dev flow (with rules_enabled=false) -> inspect resolves -> inspect_res_cards renders without mutating response_body.
        for _ in 0..32 {
            let rev_before = controls.hub.preview_rev();
            assert!(tree.press_text(&mut core, "PUBLISH_FLOW"));
            if tree.has_text("JOSE 解密明文") {
                break;
            }
            wait_preview_rev_gt(&controls, rev_before).await;
        }
        assert!(
            tree.has_text("SYNC_HUD|cards=1|orig_has_ct=true"),
            "detail should render 1 inspect response card and keep original body in {lang:?}: {:?}",
            tree.all_live_texts()
        );
        let has_live_editor = |t: &HeadlessTree| -> bool {
            t.live_node_ids()
                .into_iter()
                .any(|id| t.kinds.get(&id) == Some(&ViewKind::Input))
        };
        assert!(tree.has_text("JOSE 解密明文"));
        assert!(tree.has_text("json"));
        assert!(tree.has_text(t(lang, "高亮", "Code")));
        assert!(tree.has_text(t(lang, "树形", "Tree")));
        assert!(
            has_live_editor(&tree),
            "highlighted Inspector <Code> should mount nsh_base::editor in {lang:?}"
        );

        let tree_hint = t(
            lang,
            "双击或按 Enter 复制节点值",
            "Double-click or press Enter to copy value",
        );
        assert!(tree.press_text(&mut core, t(lang, "树形", "Tree")));
        assert!(tree.has_text(tree_hint));
        assert!(!has_live_editor(&tree));
        assert!(
            tree.has_text_containing("decoded") && tree.has_text_containing("t1.vicanso.dev"),
            "JSON tree mode should display parsed JSON fields in {lang:?}: {:?}",
            tree.all_live_texts()
        );

        assert!(tree.press_text(&mut core, t(lang, "高亮", "Code")));
        assert!(!tree.has_text(tree_hint));
        assert!(has_live_editor(&tree));
    }

    assert_eq!(
        resolve_code_editor_language(Some("json"), "{}"),
        Some("json".to_string())
    );
    assert_eq!(
        resolve_code_editor_language(Some("JSONC"), "{}"),
        Some("json".to_string())
    );
    assert_eq!(resolve_code_editor_language(Some("text"), "{}"), None);
    assert_eq!(resolve_code_editor_language(Some("plaintext"), "{}"), None);
    assert_eq!(
        resolve_code_editor_language(None, r#"{"ok":true}"#),
        Some("json".to_string())
    );
    assert_eq!(resolve_code_editor_language(None, "plain log line"), None);
}
