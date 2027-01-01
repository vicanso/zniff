use std::cell::RefCell;
use std::sync::Arc;

use super::*;

#[derive(Clone)]
struct GqlUiTestState {
    controls: Arc<Controls>,
    mut_id: u64,
    intro_id: u64,
    rest_id: u64,
}

thread_local! {
    static GQL_UI_ST: RefCell<Option<GqlUiTestState>> = const { RefCell::new(None) };
}

#[component]
fn GraphqlInspectorHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let st = GQL_UI_ST.with(|slot| slot.borrow().as_ref().unwrap().clone());
    let selected = signal(Some(st.mut_id));
    let paused = signal(None);
    let compose = Compose::from_config(&config::Config::default());
    let filter = signal(String::new());
    let baseline = signal(None);
    let folded = signal(0_u8);
    let profiles = make_profiles();
    let shown = make_shown("", Some(200), "");
    publish_detail_for_controls(&shown, &st.controls, selected.get_untracked(), lang, None);

    let c_intro = st.controls.clone();
    let c_rest = st.controls.clone();
    let c_refresh = st.controls.clone();
    let mut_id = st.mut_id;
    let intro_id = st.intro_id;
    let rest_id = st.rest_id;

    view()
        .w(px(780.0))
        .h(px(760.0))
        .flex_col()
        .gap_1()
        .child(
            ui_row()
                .gap_1()
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .on_press(move || {
                            selected.set(Some(intro_id));
                            publish_detail_for_controls(
                                &shown,
                                &c_intro,
                                Some(intro_id),
                                lang,
                                None,
                            );
                        })
                        .child(text("SEL_INTRO")),
                )
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .on_press(move || {
                            selected.set(Some(rest_id));
                            publish_detail_for_controls(&shown, &c_rest, Some(rest_id), lang, None);
                        })
                        .child(text("SEL_REST")),
                )
                .child(
                    ui_button(ButtonVariant::Ghost, ControlSize::Xs)
                        .on_press(move || {
                            c_refresh.hub.set_response_for_test(
                                mut_id,
                                200,
                                vec![("Content-Type".into(), "application/json".into())],
                            );
                            publish_detail_for_controls(
                                &shown,
                                &c_refresh,
                                Some(mut_id),
                                lang,
                                None,
                            );
                        })
                        .child(text("REFRESH_MUT")),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .child(scroll().size_full().child(ready_detail(
                    shown,
                    st.controls,
                    selected,
                    paused,
                    compose,
                    filter,
                    baseline,
                    folded,
                    profiles,
                ))),
        )
        .child(text(move || {
            format!(
                "GQL_HUD|has={}|folded={}|status={:?}",
                shown.graphql_info.with(Option::is_some),
                shown.graphql_folded.get(),
                st_status(&shown),
            )
        }))
}

fn st_status(shown: &Shown) -> String {
    shown.gql_badge.get()
}

fn seed_graphql_flows(hub: &Hub) -> (u64, u64, u64) {
    let mut_id = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http2,
        method: "POST".into(),
        host: "gql.vicanso.dev".into(),
        path: "/graphql".into(),
        url: "https://gql.vicanso.dev/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    let mut_body = serde_json::json!({
        "operationName": "CreateOrder",
        "query": "mutation CreateOrder($input: OrderInput!, $dryRun: Boolean = false) { createOrder(input: $input) { id total status } }",
        "variables": { "input": { "sku": "ZNF-1", "qty": 3 } }
    });
    hub.append_body_bytes_for_test(
        mut_id,
        session::Direction::Request,
        mut_body.to_string().as_bytes(),
    );
    hub.set_response_for_test(
        mut_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(
        mut_id,
        session::Direction::Response,
        br#"{"data":{"createOrder":{"id":"ord-1","total":99,"status":"PAID"}}}"#,
    );
    hub.mark_finished(mut_id);

    let intro_id = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http2,
        method: "POST".into(),
        host: "gql.vicanso.dev".into(),
        path: "/graphql".into(),
        url: "https://gql.vicanso.dev/graphql".into(),
        request_headers: vec![("Content-Type".into(), "application/json".into())],
    });
    hub.append_body_bytes_for_test(
        intro_id,
        session::Direction::Request,
        br#"{"operationName":"IntrospectionQuery","query":"query IntrospectionQuery { __schema { queryType { name } } }"}"#,
    );
    hub.set_response_for_test(
        intro_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    let intro_res = serde_json::json!({
        "data": {
            "__schema": {
                "queryType": { "name": "Query" },
                "mutationType": { "name": "Mutation" },
                "types": [
                    { "kind": "OBJECT", "name": "Query", "fields": [{ "name": "viewer" }, { "name": "orders" }] },
                    { "kind": "OBJECT", "name": "Mutation", "fields": [{ "name": "createOrder" }] },
                    { "kind": "OBJECT", "name": "Order", "fields": [{ "name": "id" }, { "name": "total" }] }
                ]
            }
        }
    });
    hub.append_body_bytes_for_test(
        intro_id,
        session::Direction::Response,
        intro_res.to_string().as_bytes(),
    );
    hub.mark_finished(intro_id);

    let rest_id = hub.open(session::FlowDraft {
        protocol: session::Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/health".into(),
        url: "https://api.vicanso.dev/v1/health".into(),
        request_headers: Vec::new(),
    });
    hub.set_response_for_test(
        rest_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(rest_id, session::Direction::Response, br#"{"ok":true}"#);
    hub.mark_finished(rest_id);

    (mut_id, intro_id, rest_id)
}

#[test]
fn graphql_card_renders_ast_variables_introspection_and_handles_ab_switch_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let controls = make_controls("graphql-ui");
        let verify_controls = controls.clone();
        let (mut_id, intro_id, rest_id) = seed_graphql_flows(&controls.hub);
        GQL_UI_ST.with(|slot| {
            *slot.borrow_mut() = Some(GqlUiTestState {
                controls,
                mut_id,
                intro_id,
                rest_id,
            });
        });

        let (mut core, mut tree) =
            mount_reduced::<GraphqlInspectorHarness>(Size::new(px(780.0), px(760.0)));
        core.set_content_culling(false);
        tree.pump(&mut core);

        assert!(tree.has_text_containing("GQL_HUD|has=true|folded=false|"));
        assert!(tree.has_text("GraphQL"));
        assert!(tree.has_text("CreateOrder"));
        assert!(tree.has_text("$input: OrderInput!"));
        assert!(tree.has_text("$dryRun: Boolean"));
        assert!(tree.has_text("createOrder"));
        assert!(tree.has_text("{ id, total, status }"));

        // Fold and unfold card via accessible fold button.
        assert!(tree.press_label(&mut core, t(lang, "GraphQL 检查器", "GraphQL Inspector")));
        assert!(tree.has_text_containing("GQL_HUD|has=true|folded=true|"));
        assert!(!tree.has_text("$input: OrderInput!"));

        // Same-flow refresh A -> A' preserves folded state cleanly.
        assert!(tree.press_text(&mut core, "REFRESH_MUT"));
        assert!(tree.has_text_containing("GQL_HUD|has=true|folded=true|"));

        // Unfold before inspecting Introspection flow A -> B.
        assert!(tree.press_label(&mut core, t(lang, "GraphQL 检查器", "GraphQL Inspector")));
        assert!(tree.has_text("$input: OrderInput!"));

        assert!(tree.press_text(&mut core, "SEL_INTRO"));
        assert!(tree.has_text("IntrospectionQuery"));
        assert!(tree.has_text("__schema Introspection"));
        assert!(tree.has_text("viewer, orders"));
        assert!(tree.has_text("Order"));

        // Copy summary sets status cleanly.
        assert!(tree.press_text(&mut core, t(lang, "复制摘要", "Copy")));
        assert!(matches!(
            *verify_controls.status.lock().unwrap(),
            StatusMsg::CopiedGraphqlSummary
        ));

        // Switching to plain REST flow hides GraphQL card cleanly.
        assert!(tree.press_text(&mut core, "SEL_REST"));
        assert!(tree.has_text_containing("GQL_HUD|has=false|"));
        assert!(!tree.has_text("__schema Introspection"));
    }
    GQL_UI_ST.with(|slot| *slot.borrow_mut() = None);
}
