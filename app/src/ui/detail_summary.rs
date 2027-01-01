#[allow(unused_imports)]
use super::*;

pub(crate) use zniff_ui::primitives::{HeaderLine, Phase};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DocSource {
    pub(crate) body_hash: u64,
    pub(crate) content_type: Option<String>,
    pub(crate) text: Arc<str>,
}

#[derive(Clone, Copy)]
pub(crate) struct Shown {
    pub(crate) phase: Signal<Phase>,
    pub(crate) method: Signal<String>,
    pub(crate) url: Signal<String>,
    pub(crate) protocol: Signal<String>,
    pub(crate) rules: Signal<String>,
    pub(crate) rule_hits: Signal<Vec<session::RuleHit>>,
    pub(crate) gql_badge: Signal<String>,
    pub(crate) graphql_info: Signal<Option<graphql_inspect::GraphqlInspection>>,
    pub(crate) graphql_folded: Signal<bool>,
    pub(crate) status: Signal<Option<u16>>,
    pub(crate) grpc_status: Signal<Option<i32>>,
    pub(crate) grpc_message: Signal<String>,
    pub(crate) error: Signal<String>,
    pub(crate) request_headers: Signal<Vec<HeaderLine>>,
    pub(crate) response_headers: Signal<Vec<HeaderLine>>,
    pub(crate) response_trailers: Signal<Vec<HeaderLine>>,
    pub(crate) request_body: Signal<String>,
    pub(crate) response_body: Signal<String>,
    pub(crate) request_body_bytes: Signal<usize>,
    pub(crate) response_body_bytes: Signal<usize>,
    pub(crate) request_hex: Signal<Vec<u8>>,
    pub(crate) response_hex: Signal<Vec<u8>>,
    /// Detail-pane viewport width. The hex line uses it after the pane is shown.
    pub(crate) pane_width: Signal<f32>,
    pub(crate) request_language: Signal<String>,
    pub(crate) response_language: Signal<String>,
    pub(crate) request_doc: Signal<Option<nsh_base::text_view::Document>>,
    pub(crate) response_doc: Signal<Option<nsh_base::text_view::Document>>,
    pub(crate) request_doc_source: Signal<Option<DocSource>>,
    pub(crate) response_doc_source: Signal<Option<DocSource>>,
    pub(crate) req_doc_preview: Signal<bool>,
    pub(crate) res_doc_preview: Signal<bool>,
    pub(crate) request_json: Signal<Option<JsonBody>>,
    pub(crate) response_json: Signal<Option<JsonBody>>,
    pub(crate) req_json_tree: Signal<bool>,
    pub(crate) res_json_tree: Signal<bool>,
    pub(crate) request_form: Signal<Vec<HeaderLine>>,
    pub(crate) request_note: Signal<String>,
    pub(crate) response_note: Signal<String>,
    pub(crate) inspect_overview_cards: Signal<Vec<crate::script_spec::PreviewCardNode>>,
    pub(crate) inspect_req_cards: Signal<Vec<crate::script_spec::PreviewCardNode>>,
    pub(crate) inspect_res_cards: Signal<Vec<crate::script_spec::PreviewCardNode>>,
    pub(crate) metrics: Signal<String>,
    pub(crate) timing_bar: Signal<present::TimingBreakdown>,
    pub(crate) query: Signal<Vec<HeaderLine>>,
    pub(crate) preview: Signal<String>,
    pub(crate) preview_w: Signal<f32>,
    pub(crate) preview_h: Signal<f32>,
    pub(crate) image_caption: Signal<String>,
    pub(crate) pretty: Signal<bool>,
    pub(crate) default_json_tree: Signal<bool>,
    pub(crate) messages: Signal<Vec<HeaderLine>>,
    pub(crate) llm_stream: Signal<Option<llm_stream::LlmStreamSummary>>,
    pub(crate) msg_llm_view: Signal<bool>,
    pub(crate) diff: Signal<String>,
    pub(crate) diff_old: Signal<String>,
    pub(crate) diff_new: Signal<String>,
    pub(crate) diff_baseline_label: Signal<String>,
    pub(crate) diff_scope: Signal<u8>,
    pub(crate) pinned: Signal<bool>,
    pub(crate) is_marker: Signal<bool>,
    pub(crate) comment: Signal<String>,
    pub(crate) editing_comment: Signal<bool>,
    pub(crate) repeating: Signal<bool>,
    pub(crate) repeat_count: Signal<String>,
    pub(crate) repeat_interval: Signal<String>,
    pub(crate) repeat_concurrency: Signal<String>,
    pub(crate) req_search: Signal<String>,
    pub(crate) res_search: Signal<String>,
    pub(crate) msg_search: Signal<String>,
    pub(crate) msg_dir: Signal<u8>,
    pub(crate) msg_kind: Signal<u8>,
    /// Eight hex characters of the share that pushed the selected row. Empty locally.
    pub(crate) relay: Signal<String>,
    pub(crate) request_offset: Signal<usize>,
    pub(crate) response_offset: Signal<usize>,
    pub(crate) request_window: Signal<TextWindow>,
    pub(crate) response_window: Signal<TextWindow>,
    pub(crate) request_full_text: Signal<Option<Arc<str>>>,
    pub(crate) response_full_text: Signal<Option<Arc<str>>>,
    pub(crate) req_headers_loading: Signal<bool>,
    pub(crate) res_headers_loading: Signal<bool>,
    pub(crate) req_body_loading: Signal<bool>,
    pub(crate) res_body_loading: Signal<bool>,
    pub(crate) messages_loading: Signal<bool>,
    pub(crate) diff_loading: Signal<bool>,
    pub(crate) ws: WsSendSignals,
}

#[derive(Clone, Copy)]
pub(crate) enum CopyPart {
    Url,
    Curl,
    Request,
    Response,
}

fn pad_detail(v: View) -> View {
    v.pl_3p5().pr_5().py_3p5().gap_3p5()
}

fn detail_empty_state(
    phase: Signal<Phase>,
    compose: Compose,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let langs = ui_langs();
    let msg = move |gz, ge, ez, ee| -> SharedString {
        let l = ui_lang(langs);
        if phase.get() == Phase::Gone {
            t(l, gz, ge)
        } else {
            t(l, ez, ee)
        }
        .into()
    };
    ui_col()
        .flex_grow(1.0)
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap_1p5()
        .px_6()
        .py_8()
        .child(glyph_px(28.0, || Glyph::List, || color(fg_muted())))
        .child(
            apply_type_role(
                text(move || {
                    msg(
                        "这条记录已经不在了",
                        "That flow is gone",
                        "还没有选择",
                        "Nothing selected",
                    )
                })
                .text_center(),
                TypeRole::Heading,
            )
            .text_color(fg_secondary()),
        )
        .child(
            apply_type_role(
                text(move || {
                    msg(
                        "它因为内存上限被丢掉了。",
                        "It was dropped because the session hit its memory cap.",
                        "从左边选一条流量，查看请求头、响应头和 body。",
                        "Pick a flow on the left to see headers and the body.",
                    )
                })
                .text_center(),
                TypeRole::Body,
            )
            .text_color(fg_muted()),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .mt_1p5()
                .h(move || scaled_px(CONTROL_H))
                .px_3()
                .bg(bg_control())
                .on_press(move || begin_new_request(compose, selected))
                .child(glyph_px(12.0, || Glyph::Prompt, || color(fg_secondary())))
                .child(control_text(tr("构造请求", "New request")).text_color(fg_primary())),
        )
}

struct DetailPaneCtx {
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    seq_builder: SeqBuilder,
    rows: Signal<Vec<Arc<RowLine>>>,
    list_filter: Signal<String>,
    effective_filter: Signal<String>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    filtered_stats: Signal<session::FilteredStats>,
    onboarding: OnboardingProps,
}

fn detail_idle_contents(ctx: Rc<DetailPaneCtx>) -> View {
    let standalone = use_context::<StandaloneSummaryContext>().map(|s| s.0);
    let (stats, flow_total, phase, compose, selected) = (
        ctx.filtered_stats,
        ctx.onboarding.flow_total,
        ctx.shown.phase,
        ctx.compose,
        ctx.selected,
    );
    let c_card = ctx.clone();
    view()
        .w_full()
        .flex_grow(1.0)
        .gap_3p5()
        .child(when(
            move || !standalone.is_some_and(|s| s.get()) && stats.with(|s| s.total_count > 0),
            move || {
                let c = c_card.controls.clone();
                let (rows, sb) = (c_card.rows, c_card.seq_builder);
                filtered_summary_card(stats, selected, move || {
                    begin_sequence_diagram(&c, rows, sb, compose, selected, phase)
                })
            },
        ))
        .child(
            when(
                move || should_show_onboarding(phase.get(), flow_total.get()),
                move || {
                    ui_col()
                        .w_full()
                        .flex_grow(1.0)
                        .flex_shrink_0()
                        .items_center()
                        .px_2()
                        .child(view().min_h(px(12.0)).max_h(px(64.0)).flex_grow(0.35))
                        .child(onboarding_card(
                            ctx.onboarding.clone(),
                            ctx.shown.pane_width,
                        ))
                        .child(view().min_h(px(16.0)).flex_grow(1.0))
                },
            )
            .otherwise(move || detail_empty_state(phase, compose, selected)),
        )
}

impl DetailPaneCtx {
    fn compose_view(&self) -> impl IntoElement {
        compose_box(
            self.compose,
            self.controls.clone(),
            self.selected,
            self.paused,
        )
    }

    fn seq_view(&self) -> impl IntoElement {
        sequence_diagram_panel(
            self.seq_builder,
            self.controls.clone(),
            self.selected,
            self.compose,
        )
    }

    fn redact_view(&self) -> impl IntoElement {
        redact_preview_panel(
            self.seq_builder,
            self.controls.clone(),
            self.rows,
            self.effective_filter,
        )
    }
}

fn on_detail_pane_layout(pane_px: &Cell<f32>, pane_width: Signal<f32>, b: &Bounds<Points>) {
    let w = b.size.width.0;
    pane_px.set(w);
    if w > 0.0 && (w - pane_width.get_untracked()).abs() > 1.0 {
        pane_width.set(w);
    }
}

fn detail_ready_branch(ctx: Rc<DetailPaneCtx>) -> impl IntoElement {
    let (shown, c, sel, paused, cmp, filt, base, fold, prof) = (
        ctx.shown,
        ctx.controls.clone(),
        ctx.selected,
        ctx.paused,
        ctx.compose,
        ctx.list_filter,
        ctx.baseline,
        ctx.folded,
        ctx.onboarding.profiles,
    );
    let mc = c.clone();
    when(
        move || shown.is_marker.get(),
        move || marker_detail_card(shown, mc.clone(), sel, filt),
    )
    .otherwise(move || ready_detail(shown, c.clone(), sel, paused, cmp, filt, base, fold, prof))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn detail_pane(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    seq_builder: SeqBuilder,
    rows: Signal<Vec<Arc<RowLine>>>,
    list_filter: Signal<String>,
    effective_filter: Signal<String>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    pane_px: Rc<Cell<f32>>,
    filtered_stats: Signal<session::FilteredStats>,
    detail_scroll: ElementRef,
    layout_mode: Signal<config::LayoutMode>,
    onboarding: OnboardingProps,
) -> impl IntoElement {
    let _ = layout_mode;
    let sticky_h = signal(0.0_f32);
    provide_context(DetailStickyHeight(sticky_h));
    let prof = onboarding.profiles;
    let sticky_props = DetailStickyProps {
        shown,
        controls: controls.clone(),
        selected,
        paused,
        compose,
        filter: effective_filter,
        baseline,
        profiles: prof,
        sticky_h,
    };
    let is_sticky_visible = move || {
        shown.phase.get() == Phase::Ready
            && !compose.composing.get()
            && !seq_builder.open.get()
            && !seq_builder.redact_open.get()
    };
    let ctx = Rc::new(DetailPaneCtx {
        shown,
        controls,
        selected,
        paused,
        compose,
        seq_builder,
        rows,
        list_filter,
        effective_filter,
        baseline,
        folded,
        filtered_stats,
        onboarding,
    });
    let (c1, c2, c3, c4) = (ctx.clone(), ctx.clone(), ctx.clone(), ctx.clone());
    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .bg(bg_canvas())
        .overflow_hidden()
        .child(
            scroll()
                .element_ref(&detail_scroll)
                .size_full()
                .on_layout(move |b: &Bounds<Points>| {
                    on_detail_pane_layout(&pane_px, shown.pane_width, b)
                })
                .child(
                    when(
                        move || shown.phase.get() == Phase::Ready,
                        move || detail_ready_branch(ctx.clone()),
                    )
                    .otherwise(move || {
                        let (c2, c3, c4) = (c2.clone(), c3.clone(), c4.clone());
                        when(move || compose.composing.get(), {
                            let c = c1.clone();
                            move || pad_detail(uncull_nested_scroll(view())).child(c.compose_view())
                        })
                        .otherwise(move || {
                            let (c3, c4) = (c3.clone(), c4.clone());
                            when(move || seq_builder.open.get(), {
                                let c = c2.clone();
                                move || pad_detail(uncull_nested_scroll(view())).child(c.seq_view())
                            })
                            .otherwise(move || {
                                let c4 = c4.clone();
                                when(move || seq_builder.redact_open.get(), {
                                    let c = c3.clone();
                                    move || {
                                        pad_detail(uncull_nested_scroll(view()))
                                            .child(c.redact_view())
                                    }
                                })
                                .otherwise(move || {
                                    pad_detail(uncull_nested_scroll(view()))
                                        .flex_grow(1.0)
                                        .flex_shrink_0()
                                        .child(detail_idle_contents(c4.clone()))
                                })
                            })
                        })
                    }),
                ),
        )
        .child(
            ui_scroll_edge_fade(true, bg_canvas(), bg_canvas_fade_clear(), 16.0).top(move || {
                px(if is_sticky_visible() {
                    sticky_h.get()
                } else {
                    0.0
                })
            }),
        )
        .child(ui_scroll_edge_fade(
            false,
            bg_canvas(),
            bg_canvas_fade_clear(),
            16.0,
        ))
        .child(when(is_sticky_visible, move || {
            detail_sticky_bar(sticky_props.clone())
        }))
}

#[derive(Clone)]
struct SideCardArgs {
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    inspect_ctx: InspectActionCtx,
}

fn side_card_body(args: &SideCardArgs, response: bool) -> impl IntoElement + use<> {
    let (shown, c, sel, base, fold) = (
        args.shown,
        args.controls.clone(),
        args.selected,
        args.baseline,
        args.folded,
    );
    if response {
        let no_form = signal(Vec::<HeaderLine>::new());
        let has_res = move || {
            shown.res_body_loading.get()
                || !shown.response_body.get().is_empty()
                || !shown.response_note.get().is_empty()
                || (shown.pretty.get() && !shown.preview.get().is_empty())
                || shown.response_json.with(Option::is_some)
        };
        when(has_res, move || {
            body_section(
                "响应正文",
                "Response body",
                shown.response_body,
                shown.response_hex,
                shown.response_note,
                shown.response_language,
                shown.response_doc,
                no_form,
                shown.res_search,
                true,
                shown,
                c.clone(),
                sel,
                base,
                fold,
                FOLD_RES_BODY,
                shown.res_body_loading,
            )
        })
    } else {
        let has_req = move || {
            shown.req_body_loading.get()
                || !shown.request_body.get().is_empty()
                || !shown.request_note.get().is_empty()
                || !shown.request_form.with(Vec::is_empty)
                || shown.request_json.with(Option::is_some)
        };
        when(has_req, move || {
            body_section(
                "请求正文",
                "Request body",
                shown.request_body,
                shown.request_hex,
                shown.request_note,
                shown.request_language,
                shown.request_doc,
                shown.request_form,
                shown.req_search,
                false,
                shown,
                c.clone(),
                sel,
                base,
                fold,
                FOLD_REQ_BODY,
                shown.req_body_loading,
            )
        })
    }
}

fn ready_footer_slots(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
) -> View {
    let (c_df, c_ms) = (controls.clone(), controls);
    ui_col()
        .w_full()
        .gap_3p5()
        .child(when(
            move || shown.diff_loading.get() || !shown.diff.get().is_empty(),
            move || diff_card(shown, c_df.clone(), selected, baseline, folded),
        ))
        .child(when(
            move || {
                shown.messages_loading.get()
                    || !shown.messages.with(Vec::is_empty)
                    || shown.llm_stream.with(Option::is_some)
                    || shown.ws.active.get()
            },
            move || messages_section(shown, c_ms.clone(), folded),
        ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ready_detail(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    filter: Signal<String>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let side_by_side = move || profiles.layout_mode.get() == config::LayoutMode::TopBottom;
    let inspect_ctx =
        InspectActionCtx::for_inspector(selected, filter, Some(profiles.filter_enabled));
    let side_a = SideCardArgs {
        shown,
        controls: controls.clone(),
        selected,
        baseline,
        folded,
        inspect_ctx: inspect_ctx.clone(),
    };
    let side_b = side_a.clone();
    let sticky_ctx = use_context::<DetailStickyHeight>();
    let (c_sum, c_cmp, c_mck) = (controls.clone(), controls.clone(), controls.clone());
    pad_detail(uncull_nested_scroll(view()))
        .child(when(
            move || sticky_ctx.is_some(),
            move || {
                view()
                    .w_full()
                    .h(move || px(sticky_ctx.map_or(0.0, |c| c.0.get())))
                    .flex_shrink_0()
            },
        ))
        .child(summary(
            shown, c_sum, selected, paused, compose, filter, baseline, profiles,
        ))
        .child(when(
            move || compose.composing.get(),
            move || compose_box(compose, c_cmp.clone(), selected, paused),
        ))
        .child(when(
            move || compose.inline_mock.open.get(),
            move || inline_mock_box(compose, c_mck.clone(), profiles),
        ))
        .child(inspect_preview_cards_with_actions(
            shown.inspect_overview_cards,
            inspect_ctx,
        ))
        .child(when(move || shown.graphql_info.with(Option::is_some), {
            let c_gql = controls.clone();
            move || {
                let c_copy = c_gql.clone();
                zniff_ui::graphql_card::graphql_card_view(
                    shown.graphql_info,
                    shown.graphql_folded,
                    move |text| {
                        set_clipboard(text);
                        set_status(&c_copy, StatusMsg::CopiedGraphqlSummary);
                    },
                )
            }
        }))
        .child(
            when(side_by_side, move || {
                ui_row()
                    .w_full()
                    .items_start()
                    .gap_3p5()
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3p5()
                            .child(request_cards(side_a.clone())),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap_3p5()
                            .child(response_cards(side_a.clone())),
                    )
            })
            .otherwise(move || {
                ui_col()
                    .w_full()
                    .gap_3p5()
                    .child(response_cards(side_b.clone()))
                    .child(request_cards(side_b.clone()))
            }),
        )
        .child(ready_footer_slots(
            shown, controls, selected, baseline, folded,
        ))
}

fn response_cards(args: SideCardArgs) -> impl IntoElement {
    let body = side_card_body(&args, true);
    let SideCardArgs {
        shown,
        controls,
        folded,
        inspect_ctx,
        ..
    } = args;
    let c_trailers = controls.clone();
    ui_col()
        .w_full()
        .gap_3p5()
        .child(body)
        .child(inspect_preview_cards_with_actions(
            shown.inspect_res_cards,
            inspect_ctx,
        ))
        .child(header_section(HeaderSectionProps {
            zh: "响应头",
            en: "Response headers",
            lines: shown.response_headers,
            loading: shown.res_headers_loading,
            pane_width: shown.pane_width,
            folded,
            bit: FOLD_RES_HEADERS,
            controls,
        }))
        .child(when(
            move || !shown.response_trailers.with(Vec::is_empty),
            move || {
                header_section(HeaderSectionProps {
                    zh: "响应 Trailers",
                    en: "Response Trailers",
                    lines: shown.response_trailers,
                    loading: shown.res_headers_loading,
                    pane_width: shown.pane_width,
                    folded,
                    bit: FOLD_RES_TRAILERS,
                    controls: c_trailers.clone(),
                })
            },
        ))
}

fn request_cards(args: SideCardArgs) -> impl IntoElement {
    let no_loading = signal(false);
    let body = side_card_body(&args, false);
    let SideCardArgs {
        shown,
        controls,
        folded,
        inspect_ctx,
        ..
    } = args;
    let c_q = controls.clone();
    ui_col()
        .w_full()
        .gap_3p5()
        .child(body)
        .child(inspect_preview_cards_with_actions(
            shown.inspect_req_cards,
            inspect_ctx,
        ))
        .child(when(
            move || !shown.query.with(Vec::is_empty),
            move || {
                header_section(HeaderSectionProps {
                    zh: "查询参数",
                    en: "Query",
                    lines: shown.query,
                    loading: no_loading,
                    pane_width: shown.pane_width,
                    folded,
                    bit: FOLD_QUERY,
                    controls: c_q.clone(),
                })
            },
        ))
        .child(header_section(HeaderSectionProps {
            zh: "请求头",
            en: "Request headers",
            lines: shown.request_headers,
            loading: shown.req_headers_loading,
            pane_width: shown.pane_width,
            folded,
            bit: FOLD_REQ_HEADERS,
            controls,
        }))
}

fn summary_pill(bg: impl IntoReactive<AdaptiveColor>, content: impl IntoElement) -> View {
    view()
        .px_2()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .bg(bg)
        .child(content)
}

pub(crate) fn summary_left_badges(
    shown: Shown,
    controls: Arc<Controls>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let langs = ui_langs();
    let is_tunnel = move || shown.status.get().is_none() && is_tunnel_notice(&shown.error.get());
    let has_err = move || !shown.error.get().is_empty() && shown.status.get().is_none();
    ui_row()
        .flex_wrap()
        .gap_2()
        .child(summary_pill(
            move || method_bg(&shown.method.get()),
            ui_mono_xs(move || shown.method.get())
                .font_weight(FontWeight::BOLD)
                .text_color(move || method_fg(&shown.method.get())),
        ))
        .child(summary_pill(
            move || {
                if is_tunnel() {
                    bg_control()
                } else {
                    http_status_bg(shown.status.get(), has_err())
                }
            },
            ui_mono_xs(move || {
                let err = shown.error.get();
                match shown.status.get() {
                    Some(code) => code.to_string(),
                    None if !err.is_empty() && is_tunnel_notice(&err) => {
                        t(ui_lang(langs), "隧道", "TUNNEL").into()
                    }
                    None if !err.is_empty() => "ERR".into(),
                    None => t(ui_lang(langs), "等待响应", "Waiting").into(),
                }
            })
            .tabular_nums()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || {
                if is_tunnel() {
                    fg_secondary()
                } else {
                    http_status_fg(shown.status.get(), has_err())
                }
            }),
        ))
        .child(grpc_status_pill(shown))
        .child(summary_pill(
            bg_control(),
            ui_mono_xs(move || shown.protocol.get()).text_color(fg_muted()),
        ))
        .child(detail_rule_badges(shown, profiles, controls))
        .child(when(
            move || !shown.comment.get().is_empty() && !shown.editing_comment.get(),
            move || {
                ui_button(ButtonVariant::Outline, ControlSize::Xs)
                    .h(move || scaled_px(20.0))
                    .max_w(px(180.0))
                    .overflow_hidden()
                    .px_2()
                    .rounded(px(RADIUS_SM))
                    .border_color(accent_blue_border())
                    .bg(accent_blue_soft())
                    .hover(|s| s.bg(accent_blue_soft_hover()))
                    .on_press(move || {
                        shown.repeating.set(false);
                        shown.editing_comment.set(true);
                    })
                    .child(
                        ui_xs(move || format!("# {}", shown.comment.get()))
                            .number_of_lines(1)
                            .text_overflow(EllipsizeMode::Tail)
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(accent_blue_text()),
                    )
            },
        ))
}

fn grpc_status_pill(shown: Shown) -> impl IntoElement {
    when(
        move || shown.grpc_status.get().is_some(),
        move || {
            view()
                .tooltip(ui_tooltip(move || -> SharedString {
                    let Some(code) = shown.grpc_status.get() else {
                        return SharedString::new_static("");
                    };
                    let label = zniff_core::grpc::format_grpc_status_detail(code);
                    let msg = shown.grpc_message.get();
                    if msg.is_empty() {
                        label.into()
                    } else {
                        format!("{label}: {msg}").into()
                    }
                }))
                .child(summary_pill(
                    move || {
                        shown
                            .grpc_status
                            .get()
                            .map_or_else(bg_control, grpc_status_bg)
                    },
                    ui_mono_xs(move || {
                        shown
                            .grpc_status
                            .get()
                            .map_or_else(String::new, zniff_core::grpc::format_grpc_status)
                    })
                    .tabular_nums()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || {
                        shown
                            .grpc_status
                            .get()
                            .map_or_else(fg_secondary, grpc_status_fg)
                    }),
                ))
        },
    )
}

fn grpc_message_banner(shown: Shown) -> impl IntoElement {
    when(
        move || !shown.grpc_message.get().is_empty(),
        move || {
            ui_row()
                .w_full()
                .px_2p5()
                .py_1p5()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_subtle())
                .bg(move || shown.grpc_status.get().map_or_else(bg_code, grpc_status_bg))
                .child(
                    mono(move || {
                        let code_lbl = shown.grpc_status.get().map_or_else(
                            || "gRPC".to_string(),
                            zniff_core::grpc::format_grpc_status_detail,
                        );
                        format!("{code_lbl}: {}", shown.grpc_message.get())
                    })
                    .text_size(move || scaled_px(TEXT_XS))
                    .text_color(move || {
                        shown
                            .grpc_status
                            .get()
                            .map_or_else(fg_primary, grpc_status_fg)
                    }),
                )
        },
    )
}

pub(crate) fn diagram_resume_btn(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    compose: Compose,
) -> impl IntoElement {
    let diagram_ctx = use_context::<SeqBuilder>();
    let diagram_rows = use_context::<DiagramResumeRows>();
    when(
        move || {
            diagram_ctx.is_some_and(|sb| !sb.open.get() && !sb.resume_ids.with(Vec::is_empty))
                && diagram_rows.is_some()
        },
        move || {
            let (sb, rows_ctx, c, langs) = (
                diagram_ctx.expect("seq builder context"),
                diagram_rows.expect("diagram rows context"),
                controls.clone(),
                ui_langs(),
            );
            detail_button(
                move || -> SharedString {
                    let count = sb.resume_ids.with(Vec::len);
                    match ui_lang(langs) {
                        Lang::Zh => format!("返回图表（{count}）").into(),
                        Lang::En => format!("Diagram ({count})").into(),
                    }
                },
                move || resume_sequence_diagram(&c, rows_ctx.0, sb, compose, selected, shown.phase),
            )
        },
    )
}

fn summary_comment_editor(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
) -> impl IntoElement {
    let (save_c, submit_c, clear_c) = (controls.clone(), controls.clone(), controls);
    let draft = signal(shown.comment.get_untracked());
    ui_row()
        .gap_1p5()
        .child(
            view().flex_1().min_w(px(0.0)).child(
                compose_input_on(
                    draft,
                    tr("添加备注…", "Add a note…"),
                    26.0,
                    false,
                    move |v| draft.set(v.to_string()),
                )
                .on_submit(move |v: &str| {
                    draft.set(v.to_string());
                    shown.comment.set(v.to_string());
                    save_flow_comment(&submit_c, selected.get(), shown);
                }),
            ),
        )
        .child(detail_button(tr("保存", "Save"), move || {
            shown.comment.set(draft.get_untracked());
            save_flow_comment(&save_c, selected.get(), shown);
        }))
        .child(detail_button(tr("取消", "Cancel"), move || {
            shown.editing_comment.set(false)
        }))
        .child(when(
            move || !shown.comment.with(|c| c.trim().is_empty()),
            move || {
                let c = clear_c.clone();
                ui_timed_confirm_danger_button(
                    ControlSize::Sm,
                    tr("删除", "Delete"),
                    tr("确认删除？", "Confirm?"),
                    move || {
                        shown.comment.set(String::new());
                        save_flow_comment(&c, selected.get(), shown);
                    },
                )
                .h(px(CONTROL_H))
                .px_2()
            },
        ))
}

fn summary_url_section(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    is_compact: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let (c1, c2) = (controls.clone(), controls);
    when(is_compact, move || {
        ui_row()
            .w_full()
            .flex_wrap()
            .gap_2p5()
            .child(view().flex_1().min_w(px(220.0)).child(summary_url_box(
                shown,
                c1.clone(),
                selected,
                true,
            )))
            .child(summary_metrics_text(shown))
    })
    .otherwise(move || {
        ui_col()
            .w_full()
            .gap_2p5()
            .child(summary_url_box(shown, c2.clone(), selected, false))
            .child(summary_metrics_text(shown))
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn summary(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    filter: Signal<String>,
    baseline: Signal<Option<u64>>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    let is_compact = move || profiles.layout_mode.get() == config::LayoutMode::TopBottom;
    let has_sticky = use_context::<DetailStickyHeight>().is_some();
    let langs = ui_langs();
    let (badge_c, diag_c, pri_c, mock_c, act_c, url_c, rpt_c, cmt_c, err_c) = (
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls.clone(),
        controls,
    );
    view()
        .px_3p5()
        .py(move || px(if is_compact() { 9.0 } else { 14.0 }))
        .gap(move || px(if is_compact() { 7.0 } else { 10.0 }))
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_card())
        .shadow_xs()
        .child(when(
            move || !has_sticky,
            move || {
                ui_row()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .child(summary_left_badges(shown, badge_c.clone(), profiles))
                    .child(view().flex_1())
                    .child(diagram_resume_btn(shown, diag_c.clone(), selected, compose))
                    .child(summary_primary_actions(shown, pri_c.clone(), selected))
                    .child(inline_mock_trigger_button(
                        shown,
                        mock_c.clone(),
                        selected,
                        compose,
                    ))
                    .child(detail_actions(
                        shown,
                        act_c.clone(),
                        selected,
                        paused,
                        compose,
                        filter,
                        profiles,
                        baseline,
                    ))
            },
        ))
        .child(when(
            move || !shown.relay.get().is_empty(),
            move || {
                muted_line(move || {
                    format!(
                        "{} {} {}",
                        t(ui_lang(langs), "来源", "From"),
                        t(ui_lang(langs), "中继", "relay"),
                        shown.relay.get()
                    )
                })
                .number_of_lines(1)
                .text_color(fg_secondary())
            },
        ))
        .child(summary_url_section(shown, url_c, selected, is_compact))
        .child(when(
            move || shown.repeating.get(),
            move || repeat_inline_bar(shown, rpt_c.clone(), selected),
        ))
        .child(when(
            move || shown.editing_comment.get(),
            move || summary_comment_editor(shown, cmt_c.clone(), selected),
        ))
        .child(when(
            move || shown.timing_bar.with(present::TimingBreakdown::has_content),
            move || summary_timing_bar(shown.timing_bar),
        ))
        .child(grpc_message_banner(shown))
        .child(error_summary_banner(shown, err_c, profiles))
}

fn summary_url_box(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    compact: bool,
) -> impl IntoElement {
    let hovered = signal(false);
    let url_text = ui_selectable_text(
        mono(move || shown.url.get())
            .style_with(move |s| {
                if compact {
                    s.number_of_lines(1).text_overflow(EllipsizeMode::Middle)
                } else {
                    s
                }
            })
            .text_size(move || scaled_px(TEXT_SM))
            .text_color(fg_primary()),
    );
    let url_slot = if compact {
        view()
            .flex_1()
            .min_w(px(0.0))
            .tooltip(ui_tooltip_box(
                mono(move || shown.url.get())
                    .text_size(px(TEXT_XS))
                    .text_color(fg_primary()),
            ))
            .child(url_text)
    } else {
        view().flex_1().min_w(px(0.0)).child(url_text)
    };
    dismiss_keyboard_on_touch(
        view()
            .w_full()
            .overflow_hidden()
            .px_2p5()
            .py(px(if compact { 5.0 } else { 8.0 }))
            .rounded(px(RADIUS_MD))
            .bg(bg_code())
            .border_1()
            .border_color(border_subtle())
            .flex_row()
            .items_center()
            .gap_1p5()
            .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
            .on_mouse_leave(move |_: &MouseEvent| hovered.set(false)),
    )
    .child(url_slot)
    .child(
        view()
            .w(px(ControlSize::Xs.height()))
            .h(px(ControlSize::Xs.height()))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .opacity(move || {
                if compact || hovered.get() {
                    1.0_f32
                } else {
                    0.0_f32
                }
            })
            .transition_opacity()
            .duration(move || motion_ms(MOTION_INSTANT_MS))
            .ease_out()
            .child(row_copy_button(
                "复制 URL",
                "Copy URL",
                "复制完整 URL",
                "Copy full URL",
                move || {
                    copy_part(&controls, selected.get(), CopyPart::Url);
                },
            )),
    )
}

fn summary_metrics_text(shown: Shown) -> impl IntoElement {
    ui_selectable_text(
        mono(move || shown.metrics.get())
            .tabular_nums()
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(move || scaled_px(TEXT_XS))
            .text_color(fg_muted()),
    )
}
