//! Inline Mock response editor in the detail view (E1): edit a flow's status,
//! headers, and body in place, save under `<data_dir>/mocks/`, and auto-append
//! `map-local` (+ modified `header`) rules so changes take effect immediately.

#[allow(unused_imports)]
use super::*;

#[cfg(all(test, not(target_arch = "wasm32")))]
use crate::inline_mock_io::mock_file_path;
#[cfg(not(target_arch = "wasm32"))]
use crate::inline_mock_io::{InlineMockSaveInput, persist_inline_mock_files};
#[allow(unused_imports)]
pub(crate) use crate::inline_mock_io::{
    build_inline_mock_rules, format_mock_body, format_mock_headers, is_hop_by_hop_mock_header,
    mock_rule_pattern,
};

#[cfg(test)]
use std::path::{Path, PathBuf};

/// Reactive state for the inline response mock editor attached to [`Compose`].
#[derive(Clone, Copy)]
pub(crate) struct InlineMockSignals {
    pub(crate) open: Signal<bool>,
    pub(crate) saving: Signal<bool>,
    pub(crate) flow_id: Signal<u64>,
    pub(crate) host: Signal<String>,
    pub(crate) path: Signal<String>,
    pub(crate) status: Signal<String>,
    pub(crate) headers: Signal<String>,
    pub(crate) body: Signal<String>,
    pub(crate) original_headers: Signal<Vec<(String, String)>>,
}

impl InlineMockSignals {
    pub(crate) fn new() -> Self {
        Self {
            open: signal(false),
            saving: signal(false),
            flow_id: signal(0),
            host: signal(String::new()),
            path: signal(String::new()),
            status: signal(String::new()),
            headers: signal(String::new()),
            body: signal(String::new()),
            original_headers: signal(Vec::new()),
        }
    }

    pub(crate) fn close(self) {
        self.saving.set(false);
        self.open.set(false);
    }
}

/// Opens the inline response mock editor prefilled from the selected flow.
pub(crate) fn begin_inline_mock(controls: &Arc<Controls>, id: Option<u64>, compose: Compose) {
    if refuse_relay(controls, id) {
        return;
    }
    let Some(flow) = selected_flow(controls, id) else {
        set_status(controls, StatusMsg::NeedSelection);
        return;
    };
    compose.composing.set(false);
    let mock = compose.inline_mock;
    mock.saving.set(false);
    mock.flow_id.set(flow.id);
    mock.host.set(flow.host.clone());
    mock.path.set(flow.path.clone());
    mock.status.set(flow.status.unwrap_or(200).to_string());
    mock.headers
        .set(format_mock_headers(&flow.response_headers));
    mock.original_headers.set(flow.response_headers.clone());
    mock.body.set(format_mock_body(
        &flow.response_headers,
        &flow.response_body,
    ));
    mock.open.set(true);
}

fn apply_saved_mock_rules(
    controls: &Arc<Controls>,
    compose: Compose,
    profiles: ProfileSignals,
    next_rules: String,
    mock_path: String,
) {
    profiles.rules.set(next_rules.clone());
    #[cfg(not(target_arch = "wasm32"))]
    {
        controls.hub.set_rules(&next_rules);
        if !profiles.rules_on.get_untracked() {
            profiles.rules_on.set(true);
            controls.hub.set_rules_enabled(true);
        }
        ui_save_pref(controls, PrefName::Rules, |cfg| {
            cfg.rules = next_rules;
            cfg.rules_enabled = true;
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        profiles.rules_on.set(true);
        let _ = save_config(|cfg| {
            cfg.rules = next_rules;
            cfg.rules_enabled = true;
        });
    }
    set_status(controls, StatusMsg::MappedLocal(mock_path));
    compose.inline_mock.close();
}

/// Saves the edited mock response under `<data_dir>/mocks/` and appends rules.
pub(crate) fn save_inline_mock(
    controls: &Arc<Controls>,
    compose: Compose,
    profiles: ProfileSignals,
) {
    let mock = compose.inline_mock;
    if mock.saving.get_untracked() {
        return;
    }
    let Some(status) = parse_status_code(&mock.status.get_untracked()) else {
        return;
    };
    let (host, path, flow_id) = (
        mock.host.get_untracked(),
        mock.path.get_untracked(),
        mock.flow_id.get_untracked(),
    );
    let edited_headers = parse_header_text(&mock.headers.get_untracked());
    let original_headers = mock.original_headers.get_untracked();
    let body_bytes = mock.body.get_untracked().into_bytes();

    #[cfg(not(target_arch = "wasm32"))]
    {
        let input = InlineMockSaveInput {
            host: &host,
            path: &path,
            flow_id,
            status,
            edited_headers: &edited_headers,
            original_headers: &original_headers,
            body_bytes: &body_bytes,
        };
        let (target, next_rules) = match persist_inline_mock_files(
            &ca::data_dir(),
            &profiles.rules.get_untracked(),
            &input,
        ) {
            Ok(res) => res,
            Err(err) => {
                set_status(controls, StatusMsg::SaveFailed(err.to_string()));
                return;
            }
        };
        apply_saved_mock_rules(
            controls,
            compose,
            profiles,
            next_rules,
            target.display().to_string(),
        );
    }

    #[cfg(target_arch = "wasm32")]
    {
        let payload = serde_json::json!({
            "op": "save_inline_mock",
            "host": host,
            "path": path,
            "flow_id": flow_id,
            "status": status,
            "headers": edited_headers,
            "original_headers": original_headers,
            "body_b64": session::base64_encode(&body_bytes),
        });
        mock.saving.set(true);
        let controls = Arc::clone(controls);
        spawn(async move {
            let result = controls.hub.save_inline_mock_remote(payload).await;
            mock.saving.set(false);
            match result {
                Ok((next_rules, mock_path)) => {
                    apply_saved_mock_rules(&controls, compose, profiles, next_rules, mock_path);
                }
                Err(err) => set_status(&controls, StatusMsg::SaveFailed(format!("{err:#}"))),
            }
        });
    }
}

/// Compact one-click Mock trigger button shown beside `detail_actions` in the detail summary.
pub(crate) fn inline_mock_trigger_button(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    when(
        move || shown.relay.get().is_empty(),
        move || {
            let controls = controls.clone();
            let is_open = move || compose.inline_mock.open.get();
            view()
                .tooltip(label_tip(
                    "内联编辑响应并生成 map-local 规则",
                    "Edit response inline & append map-local rule",
                ))
                .child(
                    toggle()
                        .pressed(is_open)
                        .h(px(ControlSize::Sm.height()))
                        .px_2()
                        .rounded(px(RADIUS_MD))
                        .accessibility_label("Mock")
                        .border_1()
                        .border_color(move || {
                            ui_pick(is_open(), accent_blue_border(), border_control())
                        })
                        .bg(move || ui_pick(is_open(), accent_blue_soft(), bg_control()))
                        .hover(|s| {
                            s.bg(move || {
                                ui_pick(is_open(), accent_blue_soft_hover(), bg_control_hover())
                            })
                        })
                        .active(|s| s.bg(bg_control_active()))
                        .transition_colors()
                        .duration(move || motion_ms(MOTION_INSTANT_MS))
                        .ease_out()
                        .focus_visible(apply_focus_ring)
                        .flex_row()
                        .items_center()
                        .on_change(move |_: &bool| {
                            if compose.inline_mock.open.get_untracked() {
                                compose.inline_mock.close();
                            } else {
                                begin_inline_mock(&controls, selected.get(), compose);
                            }
                        })
                        .child(control_text(tr("Mock", "Mock")).text_color(move || {
                            ui_pick(is_open(), accent_blue_text(), fg_secondary())
                        })),
                )
        },
    )
}

/// Inline Mock editor card rendered in the detail view right below the summary.
pub(crate) fn inline_mock_box(
    compose: Compose,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let mock = compose.inline_mock;
    let status_invalid = move || parse_status_code(&mock.status.get()).is_none();
    let mock_opts = |line_numbers: bool| CodeEditorOpts {
        read_only: false,
        line_numbers,
        folding: false,
        soft_wrap: true,
        font_size: 12.0,
        line_height: 18.0,
    };

    ui_card()
        .p_0()
        .gap_0()
        .overflow_hidden()
        .border_color(accent_blue_border())
        .child(inline_mock_header(
            compose,
            controls,
            profiles,
            status_invalid,
        ))
        .child(
            ui_col()
                .p_3p5()
                .gap_2p5()
                .child(inline_mock_status_row(mock, status_invalid))
                .child(mock_editor_field(
                    "响应头（Name: Value）",
                    "Response headers (Name: Value)",
                    96.0,
                    ui_code_editor(
                        move || SharedString::from(mock.headers.get()),
                        "plaintext",
                        mock_opts(false),
                        move |text| mock.headers.set(text.to_string()),
                    ),
                ))
                .child(mock_editor_field(
                    "响应正文",
                    "Response body",
                    180.0,
                    ui_code_editor(
                        move || SharedString::from(mock.body.get()),
                        move || {
                            let parsed = parse_header_text(&mock.headers.get());
                            let ct = present::content_type(&parsed);
                            SharedString::from(
                                present::editor_language(ct, &mock.body.get())
                                    .unwrap_or("plaintext"),
                            )
                        },
                        mock_opts(true),
                        move |text| mock.body.set(text.to_string()),
                    ),
                )),
        )
}

fn inline_mock_header(
    compose: Compose,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    status_invalid: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let mock = compose.inline_mock;
    let save_disabled = move || status_invalid() || mock.saving.get();
    ui_row_between()
        .flex_wrap()
        .px_3p5()
        .py_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(
            ui_row()
                .flex_1()
                .min_w(px(0.0))
                .gap_2()
                .child(section_title(tr("内联 Mock 响应", "Inline Mock Response")))
                .child(
                    ui_mono_xs(move || {
                        SharedString::from(mock_rule_pattern(&mock.host.get(), &mock.path.get()))
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .text_overflow(EllipsizeMode::Middle)
                    .text_color(fg_muted()),
                ),
        )
        .child(
            ui_row()
                .gap_1p5()
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Sm)
                        .h(move || scaled_px(26.0))
                        .px_2p5()
                        .on_press(move |_: &()| mock.close())
                        .child(control_text(tr("取消", "Cancel")).text_color(fg_secondary())),
                )
                .child(inline_mock_save_button(
                    compose,
                    controls,
                    profiles,
                    save_disabled,
                )),
        )
}

fn inline_mock_save_button(
    compose: Compose,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
    save_disabled: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    view()
        .tooltip(label_tip(
            "保存并生成 map-local 规则（Cmd/Ctrl+Enter）",
            "Save & apply map-local rule (Cmd/Ctrl+Enter)",
        ))
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Sm)
                .h(move || scaled_px(26.0))
                .px_2p5()
                .bg(move || ui_pick(save_disabled(), bg_control(), accent_blue()))
                .hover(move |s| {
                    s.bg(move || ui_pick(save_disabled(), bg_control(), accent_blue_hover()))
                })
                .active(move |s| {
                    s.bg(move || ui_pick(save_disabled(), bg_control(), accent_blue_active()))
                })
                .disabled(save_disabled)
                .disabled_style(|s| s.opacity(0.55))
                .on_press(move |_: &()| save_inline_mock(&controls, compose, profiles))
                .child(
                    control_text(tr("保存并生效", "Save & Apply"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || ui_pick(save_disabled(), fg_muted(), fg_on_accent())),
                ),
        )
}

fn inline_mock_status_row(
    mock: InlineMockSignals,
    status_invalid: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    ui_row()
        .w_full()
        .gap_2()
        .child(control_text(tr("状态码", "Status")).text_color(fg_secondary()))
        .child(view().w(px(88.0)).child(ui_validated_input(
            move || mock.status.get(),
            tr("状态码", "Status code"),
            "200",
            status_invalid,
            || false,
            move |text| mock.status.set(text.to_string()),
        )))
        .child(
            ui_muted_xs(tr(
                "保存到数据目录 mocks/ 并自动追加 map-local 规则",
                "Saves to <data_dir>/mocks/ and appends a map-local rule",
            ))
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail),
        )
}

fn mock_editor_field(
    zh: &'static str,
    en: &'static str,
    height: f32,
    editor_view: View,
) -> impl IntoElement {
    ui_col()
        .w_full()
        .gap_1()
        .child(control_text(tr(zh, en)).text_color(fg_secondary()))
        .child(
            view()
                .w_full()
                .h(px(height))
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_control())
                .bg(bg_code())
                .overflow_hidden()
                .child(editor_view),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_file_path_sanitizes_host_path_and_picks_extension() {
        let base = Path::new("/tmp/zniff-data");
        let headers = vec![(
            "Content-Type".into(),
            "application/json; charset=utf-8".into(),
        )];
        let path = mock_file_path(
            base,
            "API.Example.com:8443",
            "/v1/users/profile?tab=1",
            42,
            &headers,
            br#"{"ok":true}"#,
        );
        assert_eq!(
            path,
            PathBuf::from("/tmp/zniff-data/mocks/api.example.com_8443/v1_users_profile_42.json")
        );
    }

    #[test]
    fn build_inline_mock_rules_emits_valid_map_local_and_header_diffs() {
        let orig = vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Old".into(), "1".into()),
            ("Content-Length".into(), "12".into()),
        ];
        let edited = vec![
            ("Content-Type".into(), "application/json".into()),
            ("X-Mocked".into(), "true".into()),
            ("Cache-Control".into(), "no-store, max-age=0".into()),
        ];
        let rules = build_inline_mock_rules(
            "cors *",
            "api.example.com",
            "/v1/items?page=2",
            Some("/tmp/zniff/mocks/api.example.com/v1_items_7.json"),
            201,
            &edited,
            &orig,
        )
        .expect("rules generated");

        assert!(
            crate::rules::invalid_rule_lines(&rules).is_empty(),
            "{rules}"
        );
        let parsed = crate::rules::parse_rules(&rules);
        // cors + map-local + 2 set headers (X-Mocked, Cache-Control) + 1 del header (X-Old)
        assert_eq!(parsed.len(), 5, "parsed: {parsed:?}\nrules:\n{rules}");
        assert!(rules.contains("map-local api.example.com/v1/items"));
        assert!(rules.contains("status=201"));
        assert!(rules.contains("header api.example.com/v1/items res set X-Mocked true"));
        assert!(rules.contains("header api.example.com/v1/items res del X-Old"));
    }

    #[test]
    fn format_mock_body_pretty_prints_json_and_preserves_plain_text() {
        let json_headers = vec![("Content-Type".into(), "application/json".into())];
        let pretty = format_mock_body(&json_headers, br#"{"a":1,"b":[2,3]}"#);
        assert!(pretty.contains('\n') && pretty.contains("\"a\": 1"));

        let text_headers = vec![("Content-Type".into(), "text/plain".into())];
        assert_eq!(
            format_mock_body(&text_headers, b"hello world"),
            "hello world"
        );
    }

    #[test]
    fn format_mock_headers_omits_hop_by_hop_headers() {
        let headers = vec![
            ("Content-Type".into(), "application/json".into()),
            ("Content-Length".into(), "99".into()),
            ("Transfer-Encoding".into(), "chunked".into()),
            ("X-Custom".into(), "abc".into()),
        ];
        let text = format_mock_headers(&headers);
        assert_eq!(text, "Content-Type: application/json\nX-Custom: abc");
    }
}
