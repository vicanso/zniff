use std::cell::RefCell;
use std::sync::Arc;

use super::*;

#[derive(Clone)]
struct JsonDiffUiState {
    controls: Arc<Controls>,
    base_id: u64,
    reordered_id: u64,
    mutated_id: u64,
}

thread_local! {
    static JSON_DIFF_UI_ST: RefCell<Option<JsonDiffUiState>> = const { RefCell::new(None) };
}

fn seed_flow(hub: &Hub, path: &str, req_body: &[u8], res_body: &[u8], status: u16) -> u64 {
    let id = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: path.into(),
        url: format!("https://api.vicanso.dev{path}"),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    hub.append_body_bytes_for_test(id, session::Direction::Request, req_body);
    hub.set_response_for_test(
        id,
        status,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(id, session::Direction::Response, res_body);
    hub.mark_finished(id);
    id
}

#[component]
fn JsonDiffCardHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = JSON_DIFF_UI_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let selected = signal(Some(st.reordered_id));
    let baseline = signal(Some(st.base_id));
    let folded = signal(0_u8);
    let shown = make_shown("", None, "");
    publish_detail_for_controls(
        &shown,
        &st.controls,
        selected.get_untracked(),
        lang,
        baseline.get_untracked(),
    );

    let c_switch = st.controls.clone();
    let c_refresh = st.controls.clone();
    let id_mutated = st.mutated_id;
    let id_reordered = st.reordered_id;

    view()
        .w(px(760.0))
        .h(px(540.0))
        .flex_col()
        .gap_1()
        .child(
            ui_row()
                .gap_1()
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .on_press(move || {
                            selected.set(Some(id_mutated));
                            publish_detail_for_controls(
                                &shown,
                                &c_switch,
                                Some(id_mutated),
                                lang,
                                baseline.get_untracked(),
                            );
                        })
                        .child(text("SWITCH_TO_MUTATED")),
                )
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .on_press(move || {
                            c_refresh.hub.append_body_bytes_for_test(
                                id_reordered,
                                session::Direction::Response,
                                br#""#,
                            );
                            // Append an explicit updated response on a refreshed flow revision.
                            c_refresh.hub.set_response_for_test(
                                id_reordered,
                                200,
                                vec![(
                                    "Content-Type".into(),
                                    "application/json; charset=utf-8".into(),
                                )],
                            );
                            publish_detail_for_controls(
                                &shown,
                                &c_refresh,
                                selected.get_untracked(),
                                lang,
                                baseline.get_untracked(),
                            );
                        })
                        .child(text("REFRESH_SAME_FLOW")),
                ),
        )
        .child(diff_card(shown, st.controls, selected, baseline, folded))
        .child(text(move || {
            format!(
                "JSON_DIFF_HUD|scope={}|flag={}|old={}|new={}",
                shown.diff_scope.get(),
                shown.diff.get(),
                shown.diff_old.get().replace('\n', " | "),
                shown.diff_new.get().replace('\n', " | "),
            )
        }))
}

#[test]
fn diff_card_json_paths_scope_switch_and_ab_transitions_zh_en() {
    let mut big_a = serde_json::Map::new();
    let mut big_b = serde_json::Map::new();
    for i in 0..240 {
        let k = format!("k_{i:03}");
        big_a.insert(k.clone(), serde_json::json!(i));
        big_b.insert(k, serde_json::json!(if i == 220 { 999 } else { i }));
    }
    let big_a_bytes = serde_json::Value::Object(big_a).to_string().into_bytes();
    let big_b_bytes = serde_json::Value::Object(big_b).to_string().into_bytes();

    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let controls = make_controls("json-diff-ui");
        let base_id = seed_flow(
            &controls.hub,
            "/v1/orders",
            b"{\n  \"b\": 2,\n  \"a\": 1\n}",
            &big_a_bytes,
            200,
        );
        let reordered_id = seed_flow(
            &controls.hub,
            "/v2/orders",
            br#"{"a":1,"b":2}"#,
            &big_a_bytes,
            201,
        );
        let mutated_id = seed_flow(
            &controls.hub,
            "/v3/orders",
            br#"{"a":1,"items":[{"name":"ok"},{"name":"changed"}]}"#,
            &big_b_bytes,
            200,
        );
        JSON_DIFF_UI_ST.with(|slot| {
            *slot.borrow_mut() = Some(JsonDiffUiState {
                controls,
                base_id,
                reordered_id,
                mutated_id,
            });
        });

        let (mut core, mut tree) =
            mount_reduced::<JsonDiffCardHarness>(Size::new(px(760.0), px(540.0)));

        // Scope 0 (All): URL & pretty/minified diff shows non-zero changes.
        assert!(tree.has_text_containing("JSON_DIFF_HUD|scope=0|flag=1|"));
        assert!(tree.has_text_containing("https://api.vicanso.dev/v2/orders"));

        // Switch 0 -> 3 ("JSON 路径" / "JSON Paths"): reordered keys & identical >200-field responses show +0/-0.
        let json_paths_lbl = t(lang, "JSON 路径", "JSON Paths");
        assert!(tree.press_text(&mut core, json_paths_lbl));
        assert!(tree.has_text_containing("JSON_DIFF_HUD|scope=3|flag=1|"));
        assert!(!tree.has_text_containing("https://api.vicanso.dev/v2/orders"));
        assert!(tree.has_text_containing("$.a = 1 | $.b = 2"));
        assert!(
            !tree.has_text("+1") && !tree.has_text("-1"),
            "identical canonical JSON paths should yield 0 added/deleted stats: {:?}",
            tree.all_live_texts()
        );

        // Same-flow refresh A -> A' preserves active scope=3 cleanly.
        assert!(tree.press_text(&mut core, "REFRESH_SAME_FLOW"));
        assert!(tree.has_text_containing("JSON_DIFF_HUD|scope=3|flag=1|"));

        // Flow switch A -> B preserves scope=3 and pinpoints nested path + >200-leaf change ($.k_220).
        assert!(tree.press_text(&mut core, "SWITCH_TO_MUTATED"));
        assert!(tree.has_text_containing("JSON_DIFF_HUD|scope=3|flag=1|"));
        assert!(tree.has_text_containing("$.items[1].name = \"changed\""));
        assert!(tree.has_text_containing("$.k_220 = 999"));

        // Switch back 3 -> 0 ("全部" / "All"): restores URL/header sections.
        assert!(tree.press_text(&mut core, t(lang, "全部", "All")));
        assert!(tree.has_text_containing("JSON_DIFF_HUD|scope=0|flag=1|"));
        assert!(tree.has_text_containing("https://api.vicanso.dev/v3/orders"));

        // Clear baseline resets diff state completely.
        assert!(tree.press_text(&mut core, t(lang, "清除基准", "Clear baseline")));
        assert!(tree.has_text("JSON_DIFF_HUD|scope=0|flag=|old=|new="));
    }
    JSON_DIFF_UI_ST.with(|slot| *slot.borrow_mut() = None);
}
