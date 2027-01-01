use super::*;
use std::cell::Cell;
#[test]
fn circuit_breaker_banner_trips_and_recovers_via_retry_button_zh_en() {
    let _gate = crate::script_worker::test_gate::read_permit();
    struct TempDirGuard(std::path::PathBuf, String);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            crate::script_worker::reset_script_circuit(&self.1);
            set_test_layout_data_dir(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let script_id = format!(
            "flaky_ui_{}",
            TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        crate::script_worker::reset_script_circuit(&script_id);

        let dir = std::env::temp_dir().join(format!(
            "zniff-v05-breaker-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layouts_dir = dir.join("layouts");
        std::fs::create_dir_all(&layouts_dir).unwrap();
        let script_path = layouts_dir.join(format!("{script_id}.tsx"));
        std::fs::write(&script_path, "export default () => { while (true) {} };").unwrap();
        let _guard = TempDirGuard(dir.clone(), script_id.clone());
        set_test_layout_data_dir(Some(dir.clone()));

        thread_local! {
            static BREAKER_ID: RefCell<String> = const { RefCell::new(String::new()) };
        }
        BREAKER_ID.with(|slot| *slot.borrow_mut() = script_id.clone());

        #[component]
        fn BreakerBannerHarness() -> impl IntoElement {
            let lang = TEST_LANG.with(Cell::get);
            provide_base_contexts(lang);
            let controls = make_controls("breaker-banner");
            let profiles = make_profiles();
            let id = BREAKER_ID.with(|slot| slot.borrow().clone());
            let layout_ui = init_layout_ui_state(
                &id,
                &std::collections::BTreeMap::new(),
                profiles.layout_mode.get_untracked(),
            );
            let active_spec = layout_ui.active_spec;
            view()
                .w(px(1200.0))
                .h(px(760.0))
                .flex_col()
                .child(
                    button()
                        .on_press(move |_: &()| {
                            evaluate_active_layout(
                                layout_ui,
                                profiles.layout_mode.get_untracked(),
                                current_layout_context(),
                            );
                        })
                        .child(text("REEVAL_ACTIVE")),
                )
                .child(layout_error_banner(layout_ui, profiles, controls))
                .child(text(move || {
                    format!(
                        "ACTIVE_SPEC|name={}|tripped={}|footer={:?}",
                        active_spec.with(|s| s.name.clone()),
                        layout_ui.circuit_tripped.get(),
                        active_spec.with(|s| s.footer),
                    )
                }))
        }

        let (mut core, mut tree) = mount::<BreakerBannerHarness>(Size::new(px(1200.0), px(760.0)));
        // 1 timeout during init + 2 more explicit evaluations = 3 strikes -> trips breaker.
        assert!(tree.has_text_containing("tripped=false"));
        assert!(tree.press_text(&mut core, "REEVAL_ACTIVE"));
        assert!(tree.has_text_containing("tripped=false"));
        assert!(tree.press_text(&mut core, "REEVAL_ACTIVE"));
        assert!(tree.has_text_containing("tripped=true"));
        assert!(crate::script_worker::is_circuit_tripped(&script_id));

        let retry_lbl = match lang {
            Lang::Zh => "重试启用",
            Lang::En => "Retry script",
        };
        let paused_prefix = match lang {
            Lang::Zh => "自定义布局连续超时已自动熔断",
            Lang::En => "Custom layout auto-paused after repeated timeouts",
        };
        assert!(tree.has_text_containing(paused_prefix));
        assert!(tree.has_text(retry_lbl));

        // Fix the script on disk and recover via the Retry button in the banner.
        std::fs::write(
            &script_path,
            r#"import { Layout, Row, Pane } from "zniff/layout";
export default () => (
  <Layout name="Recovered QA" footer="top">
    <Row>
      <Pane name="flow_list" size="48%" />
      <Pane name="detail" size="1fr" />
    </Row>
  </Layout>
);
"#,
        )
        .unwrap();

        assert!(tree.press_text(&mut core, retry_lbl));
        assert!(!crate::script_worker::is_circuit_tripped(&script_id));
        assert!(!tree.has_text_containing(paused_prefix));
        assert!(tree.has_text("ACTIVE_SPEC|name=Recovered QA|tripped=false|footer=Top"));
    }
}

fn wait_inspect_ready(controls: &Controls, flow_id: u64) {
    let flow = controls.hub.with_session(|s| s.hydrated(flow_id)).unwrap();
    for _ in 0..80 {
        if matches!(
            controls.hub.inspect_flow_scripts(&flow),
            Some(crate::script_spec::ScriptInspectLookup::Ready(_))
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[derive(Clone)]
struct InspectPreviewHarnessState {
    controls: Arc<Controls>,
    id_a: u64,
    id_b: u64,
}

thread_local! {
    static INSPECT_HARNESS: RefCell<Option<InspectPreviewHarnessState>> = const { RefCell::new(None) };
}

#[component]
fn PreviewCardHarness() -> impl IntoElement {
    provide_base_contexts(Lang::Zh);
    provide_mono_font(false);
    let st = INSPECT_HARNESS.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let shown = make_shown("", Some(200), "");
    let c1 = st.controls.clone();
    let c2 = st.controls.clone();
    let id_a = st.id_a;
    let id_b = st.id_b;
    view()
        .w(px(900.0))
        .h(px(700.0))
        .flex_col()
        .child(
            button()
                .on_press(move |_: &()| {
                    publish_detail_for_controls(&shown, &c1, Some(id_a), Lang::Zh, None);
                })
                .child(text("SELECT_A")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    publish_detail_for_controls(&shown, &c2, Some(id_b), Lang::Zh, None);
                })
                .child(text("SELECT_B")),
        )
        .child(inspect_preview_cards(shown.inspect_overview_cards))
        .child(text(move || {
            format!(
                "STATE|pretty={}|cards={}|note={}",
                shown.pretty.get(),
                shown.inspect_overview_cards.with(Vec::len),
                shown.response_note.get(),
            )
        }))
}

fn setup_decrypt_inspector_fixtures() -> (Arc<Controls>, TempCleanup, u64, u64) {
    let controls = make_controls("inspect-preview-cards");
    let dir = controls.hub.ca.dir().to_path_buf();
    let cleanup = TempCleanup(dir.clone());
    let scripts_dir = dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    std::fs::write(
        scripts_dir.join("dec.tsx"),
        r#"
import type { InspectContext } from "zniff/script";
import { Section, Badge, KeyValue, Code } from "zniff/script";
export const meta = {
  name: "Decrypt Inspector",
  match: "api.vicanso.dev",
};
export function inspect(ctx: InspectContext) {
  return {
    overview: {
      view: (
        <Section title="解密摘要">
          <Badge tone="ok">AES-256-GCM</Badge>
          <KeyValue label="Host" value={ctx.host} />
          <Code language="json">{'{"plain":"ok"}'}</Code>
        </Section>
      ),
    },
  };
}
"#,
    )
    .unwrap();

    controls
        .hub
        .set_scripts(&[crate::script_spec::ScriptConfig {
            id: "dec".into(),
            enabled: true,
            vars: std::collections::BTreeMap::new(),
        }]);
    controls.hub.set_rules("");
    // Inspector scripts run independently even when global Rules are disabled.
    controls.hub.set_rules_enabled(false);

    let id_a = seed_http_flow(
        &controls,
        "api.vicanso.dev",
        "/v1/cipher",
        200,
        b"\x01\x02encrypted",
    );
    let id_b = seed_http_flow(
        &controls,
        "cdn.vicanso.dev",
        "/plain",
        200,
        br#"{"plain_flow":true}"#,
    );
    (controls, cleanup, id_a, id_b)
}

#[test]
fn inspect_cards_transition_from_inspected_flow_to_plain_flow_resets_cards() {
    let (controls, _cleanup, id_a, id_b) = setup_decrypt_inspector_fixtures();
    INSPECT_HARNESS.with(|slot| {
        *slot.borrow_mut() = Some(InspectPreviewHarnessState {
            controls: controls.clone(),
            id_a,
            id_b,
        });
    });

    let (mut core, mut tree) = mount::<PreviewCardHarness>(Size::new(px(900.0), px(700.0)));
    assert!(tree.press_text(&mut core, "SELECT_A"));
    // Poll briefly until async inspect worker caches the result for flow A.
    wait_inspect_ready(&controls, id_a);
    assert!(tree.press_text(&mut core, "SELECT_A"));
    assert!(tree.has_text("STATE|pretty=true|cards=1|note="));
    assert!(tree.has_text("解密摘要"));
    assert!(tree.has_text("AES-256-GCM"));
    assert!(tree.has_text("api.vicanso.dev"));

    // Transition A -> B (plain flow without matching inspector): pretty stays preserved, cards reset.
    assert!(tree.press_text(&mut core, "SELECT_B"));
    assert!(tree.has_text("STATE|pretty=true|cards=0|note="));
    assert!(!tree.has_text("解密摘要"));
    assert!(!tree.has_text("AES-256-GCM"));
}

#[derive(Clone)]
struct PureInsertState {
    controls: Arc<Controls>,
    id_a: u64,
    id_b: u64,
}

thread_local! {
    static PURE_INSERT_ST: RefCell<Option<PureInsertState>> = const { RefCell::new(None) };
}

#[component]
fn PureInsertHarness() -> impl IntoElement {
    use crate::script_spec::{HookViewAction, PreviewCardNode, PreviewTone};

    provide_base_contexts(Lang::Zh);
    provide_mono_font(false);
    let st = PURE_INSERT_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let profiles = make_profiles();
    let selected = signal(None::<u64>);
    let modal_open = signal(None::<ActionRunModalData>);
    let shown = make_shown("", Some(200), "");
    let ctx =
        InspectActionCtx::for_inspector(selected, profiles.filter, Some(profiles.filter_enabled));
    let c1 = st.controls.clone();
    let c2 = st.controls.clone();
    let id_a = st.id_a;
    let id_b = st.id_b;
    view()
        .w(px(960.0))
        .h(px(760.0))
        .flex_col()
        .child(
            button()
                .on_press(move |_: &()| {
                    selected.set(Some(id_a));
                    publish_detail_for_controls(&shown, &c1, Some(id_a), Lang::Zh, None);
                })
                .child(text("LOAD_A")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    selected.set(Some(id_b));
                    publish_detail_for_controls(&shown, &c2, Some(id_b), Lang::Zh, None);
                })
                .child(text("LOAD_B")),
        )
        .child(
            button()
                .on_press(move |_: &()| {
                    modal_open.set(Some(ActionRunModalData {
                        script_id: "audit".into(),
                        summary: "Modal summary ok".into(),
                        view: vec![PreviewCardNode::Badge {
                            tone: PreviewTone::Ok,
                            text: "MODAL_BADGE".into(),
                            action: HookViewAction::default(),
                        }],
                        duration_ms: 12,
                    }));
                })
                .child(text("OPEN_RUN_MODAL")),
        )
        .child(inspect_preview_cards_with_actions(
            shown.inspect_overview_cards,
            ctx.clone(),
        ))
        .child(inspect_preview_cards_with_actions(
            shown.inspect_req_cards,
            ctx.clone(),
        ))
        .child(text(move || {
            format!("ORIG_REQ={}", shown.request_body.get())
        }))
        .child(inspect_preview_cards_with_actions(
            shown.inspect_res_cards,
            ctx,
        ))
        .child(text(move || {
            format!("ORIG_RES={}", shown.response_body.get())
        }))
        .child(text(move || {
            format!(
                "HUD|sel={:?}|filter={}|pretty={}|ov={}|req={}|res={}",
                selected.get(),
                profiles.filter.get(),
                shown.pretty.get(),
                shown.inspect_overview_cards.with(Vec::len),
                shown.inspect_req_cards.with(Vec::len),
                shown.inspect_res_cards.with(Vec::len),
            )
        }))
        .child(action_run_modal(modal_open, selected, profiles))
}

fn setup_pure_insert_fixtures() -> (Arc<Controls>, TempCleanup, u64, u64) {
    let controls = make_controls("inspect-pure-insert");
    let dir = controls.hub.ca.dir().to_path_buf();
    let cleanup = TempCleanup(dir.clone());

    let id_a = controls.hub.open(crate::session::FlowDraft {
        protocol: crate::session::Protocol::Http11,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/orders?page=1".into(),
        url: "https://api.vicanso.dev/v1/orders?page=1".into(),
        request_headers: vec![("X-Origin-Hdr".into(), "kept".into())],
    });
    controls.hub.append_body_bytes_for_test(
        id_a,
        crate::session::Direction::Request,
        b"{\"req\":1}",
    );
    controls.hub.set_response_for_test(
        id_a,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    controls.hub.append_body_bytes_for_test(
        id_a,
        crate::session::Direction::Response,
        b"{\"res\":2}",
    );
    controls.hub.mark_finished(id_a);

    let id_b = seed_http_flow(
        &controls,
        "cdn.vicanso.dev",
        "/plain",
        200,
        br#"{"plain":true}"#,
    );

    let scripts_dir = dir.join("scripts");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    let tsx = format!(
        r#"
import type {{ InspectContext }} from "zniff/script";
import {{ Badge, Callout, Collapsible, Col, Table, Tabs, Tab, Text }} from "zniff/script";

export const meta = {{
  name: "Multi-Slot Inspector",
  match: "api.vicanso.dev",
}};

export function inspect(ctx: InspectContext) {{
  return {{
    overview: {{
      view: <Badge tone="accent" setFilter="host:api.vicanso.dev">FILTER_V</Badge>,
    }},
    request: {{
      view: (
        <Col>
          <Badge tone="neutral">REQ_INSPECT_SIDE</Badge>
          <Callout tone="warn" title="Req Live Callout">
            Kept alongside original body
            <Badge tone="accent" selectFlowId={{{id_b}}}>JUMP_B</Badge>
          </Callout>
        </Col>
      ),
    }},
    response: {{
      view: (
        <Col>
          <Badge tone="ok">RES_INSPECT_SIDE</Badge>
          <Collapsible title="细节折叠" defaultOpen={{false}}>
            <Text tone="ok" size="sm">隐藏详细字段</Text>
          </Collapsible>
          <Tabs>
            <Tab label="概要">
              <Badge tone="ok">TAB1_ACTIVE</Badge>
            </Tab>
            <Tab label="表格">
              <Table columns={{["Field", "Val"]}} rows={{[["env", "vicanso-prod"]]}} />
            </Tab>
          </Tabs>
        </Col>
      ),
    }},
  }};
}}
"#
    );
    std::fs::write(scripts_dir.join("ins.tsx"), tsx).unwrap();
    controls
        .hub
        .set_scripts(&[crate::script_spec::ScriptConfig {
            id: "ins".into(),
            enabled: true,
            vars: std::collections::BTreeMap::new(),
        }]);
    controls.hub.set_rules("");
    controls.hub.set_rules_enabled(false);
    (controls, cleanup, id_a, id_b)
}

#[test]
fn inspect_pure_insertion_components_actions_and_modal_transitions() {
    let (controls, _cleanup, id_a, id_b) = setup_pure_insert_fixtures();
    PURE_INSERT_ST.with(|slot| {
        *slot.borrow_mut() = Some(PureInsertState {
            controls: controls.clone(),
            id_a,
            id_b,
        });
    });

    let (mut core, mut tree) = mount_reduced::<PureInsertHarness>(Size::new(px(960.0), px(760.0)));
    assert!(tree.press_text(&mut core, "LOAD_A"));
    wait_inspect_ready(&controls, id_a);
    assert!(tree.press_text(&mut core, "LOAD_A"));

    // Pure insertion: all 3 inspect(ctx) slots AND original bodies coexist cleanly.
    assert!(tree.has_text("FILTER_V"));
    assert!(tree.has_text("REQ_INSPECT_SIDE"));
    assert!(tree.has_text("RES_INSPECT_SIDE"));
    assert!(tree.has_text("Req Live Callout"));
    assert!(tree.has_text_containing("\"req\": 1"));
    assert!(tree.has_text_containing("\"res\": 2"));
    assert!(tree.has_text("TAB1_ACTIVE"));
    assert!(!tree.has_text("vicanso-prod"));
    assert!(!tree.has_text("隐藏详细字段"));

    // Interactive Tabs + Collapsible + Host Actions (`setFilter`, `selectFlowId`).
    assert!(tree.press_text(&mut core, "表格"));
    assert!(tree.has_text("vicanso-prod"));
    assert!(tree.press_text(&mut core, "细节折叠"));
    assert!(tree.has_text("隐藏详细字段"));

    assert!(tree.press_text(&mut core, "FILTER_V"));
    assert!(tree.has_text(&format!(
        "HUD|sel=Some({id_a})|filter=host:api.vicanso.dev|pretty=true|ov=1|req=1|res=1"
    )));

    assert!(tree.press_text(&mut core, "JUMP_B"));
    assert!(tree.has_text_containing(&format!("HUD|sel=Some({id_b})|")));

    // A -> B transition clears all 3 inspect slot signals while keeping pretty and showing plain B.
    assert!(tree.press_text(&mut core, "LOAD_B"));
    assert!(tree.has_text(&format!(
        "HUD|sel=Some({id_b})|filter=host:api.vicanso.dev|pretty=true|ov=0|req=0|res=0"
    )));
    assert!(!tree.has_text("Req Live Callout"));

    // onAction/onRun modal opens cleanly and closes on Escape.
    assert!(tree.press_text(&mut core, "OPEN_RUN_MODAL"));
    assert!(tree.has_text("MODAL_BADGE"));
    assert!(tree.has_text("Modal summary ok"));
    assert!(tree.press_escape(&mut core, false));
    assert!(!tree.has_text("MODAL_BADGE"));
}

#[derive(Clone)]
struct PreviewStampTestState {
    controls: Arc<Controls>,
    id_a: u64,
    id_b: u64,
}

thread_local! {
    static PREVIEW_STAMP_ST: RefCell<Option<PreviewStampTestState>> = const { RefCell::new(None) };
}

#[component]
fn PreviewStampRefreshHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = PREVIEW_STAMP_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let selected = signal(None::<u64>);
    let shown = make_shown("", None, "");
    let publish_count = signal(0_usize);
    let (init_stamp, _) = compute_detail_stamp(
        &st.controls,
        LIVE_TAB_ID,
        None,
        None,
        shown.pretty.get_untracked(),
        lang,
        shown.diff_scope.get_untracked(),
    );
    let seen_stamp = stored(init_stamp);
    let run_tick: Rc<dyn Fn()> = Rc::new({
        let controls = st.controls.clone();
        move || {
            let sel_now = selected.get_untracked();
            let (stamp, _) = compute_detail_stamp(
                &controls,
                LIVE_TAB_ID,
                sel_now,
                None,
                shown.pretty.get_untracked(),
                lang,
                shown.diff_scope.get_untracked(),
            );
            if stamp != seen_stamp.get() {
                seen_stamp.replace(stamp);
                publish_count.update(|n| *n += 1);
                publish_detail_for_controls(&shown, &controls, sel_now, lang, None);
            }
        }
    });
    let (tick_a, tick_b, tick_only, tick_noise) = (
        Rc::clone(&run_tick),
        Rc::clone(&run_tick),
        Rc::clone(&run_tick),
        Rc::clone(&run_tick),
    );
    let noise_controls = st.controls.clone();
    let (id_a, id_b) = (st.id_a, st.id_b);

    view()
        .w(px(900.0))
        .h(px(640.0))
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_a));
                            tick_a();
                        })
                        .child(text("SELECT_A")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| tick_only())
                        .child(text("TICK")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            seed_http_flow(
                                &noise_controls,
                                "noise.vicanso.dev",
                                "/health",
                                200,
                                br#"{"noise":true}"#,
                            );
                            tick_noise();
                        })
                        .child(text("NOISE_TICK")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(id_b));
                            tick_b();
                        })
                        .child(text("SELECT_B")),
                ),
        )
        .child(inspect_preview_cards(shown.inspect_overview_cards))
        .child(text(move || {
            format!(
                "HUD|sel={:?}|pubs={}|cards={}",
                selected.get(),
                publish_count.get(),
                shown.inspect_overview_cards.with(Vec::len),
            )
        }))
}

fn setup_inspect_stamp_fixture(idx: usize) -> (Arc<Controls>, u64, u64) {
    let tag = if idx == 0 {
        "inspect-stamp-zh"
    } else {
        "inspect-stamp-en"
    };
    let controls = make_controls(tag);
    let scripts_dir = controls.hub.ca.dir().join("scripts");
    std::fs::create_dir_all(&scripts_dir).unwrap();
    std::fs::write(
        scripts_dir.join("stamp-inspect.tsx"),
        r#"
import type { InspectContext } from "zniff/script";
import { Badge } from "zniff/script";

export const meta = {
  name: "Stamp Refresh Inspector",
  match: "api.vicanso.dev/api/inspect-demo",
};

export function inspect(ctx: InspectContext) {
  return {
    overview: {
      view: <Badge tone="ok">StampRefreshOk</Badge>,
    },
  };
}
"#,
    )
    .unwrap();
    controls
        .hub
        .set_scripts(&[crate::script_spec::ScriptConfig {
            id: "stamp-inspect".into(),
            enabled: true,
            vars: std::collections::BTreeMap::new(),
        }]);
    controls.hub.set_rules("");
    controls.hub.set_rules_enabled(false);
    let body_a = if idx == 0 {
        br#"{"payload":"vicanso_stamp_refresh_case_zh_01"}"#.as_slice()
    } else {
        br#"{"payload":"vicanso_stamp_refresh_case_en_002"}"#.as_slice()
    };
    let id_a = seed_http_flow(
        &controls,
        "api.vicanso.dev",
        "/api/inspect-demo",
        200,
        body_a,
    );
    let id_b = seed_http_flow(
        &controls,
        "plain.vicanso.dev",
        "/plain",
        200,
        br#"{"ok":true}"#,
    );
    (controls, id_a, id_b)
}

pub(super) async fn wait_preview_rev_gt(controls: &Controls, rev_before: u64) {
    for _ in 0..500 {
        if controls.hub.preview_rev() > rev_before {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!(
        "preview_rev did not increment after inspect script resolved (before={rev_before}, current={})",
        controls.hub.preview_rev()
    );
}

#[tokio::test]
async fn inspect_completion_bumps_detail_stamp_and_republishes_without_reselecting_zh_en() {
    for (idx, lang) in [Lang::Zh, Lang::En].into_iter().enumerate() {
        TEST_LANG.set(lang);
        let (controls, id_a, id_b) = setup_inspect_stamp_fixture(idx);
        let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
        PREVIEW_STAMP_ST.with(|slot| {
            *slot.borrow_mut() = Some(PreviewStampTestState {
                controls: controls.clone(),
                id_a,
                id_b,
            });
        });

        let (mut core, mut tree) =
            mount::<PreviewStampRefreshHarness>(Size::new(px(900.0), px(640.0)));
        let rev_before = controls.hub.preview_rev();
        let (stamp_before, _) =
            compute_detail_stamp(&controls, LIVE_TAB_ID, Some(id_a), None, true, lang, 0);

        assert!(tree.press_text(&mut core, "SELECT_A"));
        assert!(
            tree.has_text(&format!("HUD|sel=Some({id_a})|pubs=1|cards=0")),
            "initial select in {lang:?} should publish before background inspect completes; texts={:?}",
            tree.all_live_texts()
        );

        // Wait purely on Hub::preview_rev() without touching selection.
        wait_preview_rev_gt(&controls, rev_before).await;
        let (stamp_after, _) =
            compute_detail_stamp(&controls, LIVE_TAB_ID, Some(id_a), None, true, lang, 0);
        assert_ne!(stamp_before, stamp_after);

        // Next tick re-publishes detail automatically without changing selection.
        let mut expected_pubs = 1_usize;
        for _ in 0..8 {
            let rev_before_tick = controls.hub.preview_rev();
            assert!(tree.press_text(&mut core, "TICK"));
            expected_pubs += 1;
            if tree.has_text("StampRefreshOk") {
                break;
            }
            wait_preview_rev_gt(&controls, rev_before_tick).await;
        }
        let expected_ready = format!("HUD|sel=Some({id_a})|pubs={expected_pubs}|cards=1");
        assert!(
            tree.has_text(&expected_ready) && tree.has_text("StampRefreshOk"),
            "detail in {lang:?} must auto-refresh with inspect card; expected={expected_ready} texts={:?}",
            tree.all_live_texts()
        );

        // Unrelated steady-state traffic bumps generation, NOT preview_rev -> zero extra re-publishes.
        let gen_before = controls.hub.generation();
        let preview_rev_before = controls.hub.preview_rev();
        assert!(tree.press_text(&mut core, "NOISE_TICK"));
        assert!(controls.hub.generation() > gen_before);
        assert_eq!(controls.hub.preview_rev(), preview_rev_before);
        assert!(tree.has_text(&expected_ready));

        // A -> B transition clears inspect cards cleanly.
        assert!(tree.press_text(&mut core, "SELECT_B"));
        assert!(tree.has_text(&format!(
            "HUD|sel=Some({id_b})|pubs={}|cards=0",
            expected_pubs + 1
        )));
        assert!(!tree.has_text("StampRefreshOk"));
    }
}
