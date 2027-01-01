use nsh_base::{button, collapsible};
use nsh_core::EllipsizeMode;

use crate::prelude::*;

const MAX_UI_SCHEMA_TYPES: usize = 24;

fn kind_badge(kind: graphql_inspect::GraphqlOpKind) -> View {
    let (bg, border, fg) = match kind {
        graphql_inspect::GraphqlOpKind::Query => {
            (accent_blue_soft(), accent_blue_border(), accent_blue_text())
        }
        graphql_inspect::GraphqlOpKind::Mutation => {
            (bg_control(), border_control(), status_warn_fg())
        }
        graphql_inspect::GraphqlOpKind::Subscription => {
            (bg_control(), border_control(), status_ok_fg())
        }
    };
    view()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border)
        .bg(bg)
        .flex_shrink_0()
        .child(
            ui_mono_xs(kind.as_str())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg),
        )
}

fn graphql_pill(label: impl Into<SharedString>, color: AdaptiveColor) -> View {
    view()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(border_control())
        .bg(bg_code())
        .flex_shrink_0()
        .child(ui_mono_xs(label.into()).text_color(color))
}

fn render_variables_block(vars: &[graphql_inspect::GraphqlVariable], lang: Lang) -> View {
    ui_col()
        .w_full()
        .gap_1()
        .child(ui_muted_xs(t(lang, "变量定义与实参", "Variables")).font_weight(UI_WEIGHT_MEDIUM))
        .child(
            view()
                .w_full()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_code())
                .px_2p5()
                .py_1p5()
                .flex_col()
                .gap_1()
                .children(vars.iter().map(|var| {
                    let decl = if var.var_type.is_empty() {
                        format!("${}", var.name)
                    } else {
                        format!("${}: {}", var.name, var.var_type)
                    };
                    let mut row = ui_row()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(
                            ui_mono_xs(decl)
                                .font_weight(UI_WEIGHT_MEDIUM)
                                .text_color(fg_primary()),
                        );
                    if let Some(def) = &var.default_value {
                        row = row.child(ui_mono_xs(format!("= {def}")).text_color(fg_muted()));
                    }
                    if let Some(val) = &var.runtime_value {
                        row = row.child(
                            ui_mono_xs(format!("-> {val}"))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_overflow(EllipsizeMode::Tail)
                                .text_color(accent_blue_text()),
                        );
                    }
                    row
                })),
        )
}

fn render_selections_block(
    selections: &[graphql_inspect::GraphqlSelectionField],
    lang: Lang,
) -> View {
    ui_col()
        .w_full()
        .gap_1()
        .child(ui_muted_xs(t(lang, "选择字段", "Selection Fields")).font_weight(UI_WEIGHT_MEDIUM))
        .child(
            view()
                .w_full()
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(border_subtle())
                .bg(bg_code())
                .px_2p5()
                .py_1p5()
                .flex_col()
                .gap_1()
                .children(selections.iter().map(|sel| {
                    let mut row = ui_row()
                        .w_full()
                        .min_w(px(0.0))
                        .flex_wrap()
                        .items_center()
                        .gap_1p5()
                        .child(
                            ui_mono_xs(sel.name.clone())
                                .font_weight(UI_WEIGHT_MEDIUM)
                                .text_color(fg_primary()),
                        );
                    if !sel.children.is_empty() {
                        row = row.child(
                            ui_mono_xs(format!("{{ {} }}", sel.children.join(", ")))
                                .flex_1()
                                .min_w(px(0.0))
                                .text_overflow(EllipsizeMode::Tail)
                                .text_color(fg_secondary()),
                        );
                    }
                    row
                })),
        )
}

fn render_operation_block(
    idx: usize,
    is_batch: bool,
    op: &graphql_inspect::GraphqlOperationInfo,
    lang: Lang,
) -> View {
    let title = if is_batch {
        format!("#{} {}", idx + 1, op.effective_name)
    } else {
        op.effective_name.clone()
    };
    let mut col = ui_col().w_full().gap_2().child(
        ui_row()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(kind_badge(op.kind))
            .child(
                ui_mono_xs(title)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_primary()),
            ),
    );
    if !op.variables.is_empty() {
        col = col.child(render_variables_block(&op.variables, lang));
    }
    if !op.selections.is_empty() {
        col = col.child(render_selections_block(&op.selections, lang));
    }
    col
}

fn render_root_field_row(label: &'static str, fields: &[String]) -> View {
    let count = fields.len().to_string();
    let preview = fields.join(", ");
    ui_row()
        .w_full()
        .min_w(px(0.0))
        .items_start()
        .gap_2()
        .child(graphql_pill(
            format!("{label} ({count})"),
            accent_blue_text(),
        ))
        .child(
            ui_mono_xs(preview)
                .flex_1()
                .min_w(px(0.0))
                .text_overflow(EllipsizeMode::Tail)
                .text_color(fg_secondary()),
        )
}

fn render_introspection_block(
    schema: &graphql_inspect::GraphqlIntrospectionSummary,
    lang: Lang,
) -> View {
    let mut col = ui_col().w_full().gap_2().pt_1().child(
        ui_row()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(graphql_pill("__schema Introspection", accent_blue_text()))
            .child(card_count_badge(schema.total_types.to_string()))
            .child(ui_muted_xs(t(lang, "个自定义类型", "custom types"))),
    );

    let mut roots = ui_col()
        .w_full()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .px_2p5()
        .py_1p5()
        .gap_1();
    let mut has_roots = false;
    for (label, list) in [
        ("Query", &schema.query_fields),
        ("Mutation", &schema.mutation_fields),
        ("Subscription", &schema.subscription_fields),
    ] {
        if !list.is_empty() {
            has_roots = true;
            roots = roots.child(render_root_field_row(label, list));
        }
    }
    if has_roots {
        col = col.child(roots);
    }

    if !schema.custom_types.is_empty() {
        let shown = &schema.custom_types[..schema.custom_types.len().min(MAX_UI_SCHEMA_TYPES)];
        let extra = schema.total_types.saturating_sub(shown.len());
        let mut types_box = ui_col()
            .w_full()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(border_subtle())
            .bg(bg_code())
            .px_2p5()
            .py_1p5()
            .gap_1()
            .children(shown.iter().map(|ty| {
                let fields_line = ty.fields.join(", ");
                ui_row()
                    .w_full()
                    .min_w(px(0.0))
                    .items_center()
                    .gap_1p5()
                    .child(graphql_pill(ty.kind.clone(), fg_muted()))
                    .child(
                        ui_mono_xs(ty.name.clone())
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(fg_primary()),
                    )
                    .child(
                        ui_mono_xs(fields_line)
                            .flex_1()
                            .min_w(px(0.0))
                            .text_overflow(EllipsizeMode::Tail)
                            .text_color(fg_secondary()),
                    )
            }));
        if extra > 0 {
            types_box = types_box.child(ui_muted_xs(format!(
                "+{extra} {}",
                t(lang, "个更多类型", "more types")
            )));
        }
        col = col.child(types_box);
    }
    col
}

fn graphql_header_bar(
    info: Signal<Option<graphql_inspect::GraphqlInspection>>,
    folded: Signal<bool>,
    on_copy: impl Fn(String) + Clone + 'static,
) -> View {
    let langs = ui_langs();
    let fold_toggle = button()
        .min_w(px(0.0))
        .flex_1()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .px_1()
        .py_0p5()
        .rounded(px(RADIUS_SM))
        .hover(|s| s.bg(bg_control_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt("GraphQL 检查器", "GraphQL Inspector"))
        .expanded(move || Some(!folded.get()))
        .on_press(move |_: &()| folded.set(!folded.get()))
        .child(ui_rotating_chevron(
            13.0,
            move || !folded.get(),
            || color(fg_muted()),
        ))
        .child(section_title(tr("GraphQL", "GraphQL")))
        .child(dynamic(move || {
            let lang = ui_lang(langs);
            info.with(|opt| {
                let Some(ins) = opt.as_ref() else {
                    return view();
                };
                let mut strip = ui_row().flex_wrap().items_center().gap_1p5();
                if ins.is_batch {
                    strip = strip.child(graphql_pill(
                        format!("{} · {}", t(lang, "批量", "Batch"), ins.operations.len()),
                        accent_blue_text(),
                    ));
                } else if let Some(first) = ins.operations.first() {
                    strip = strip
                        .child(kind_badge(first.kind))
                        .child(card_count_badge(first.effective_name.clone()));
                }
                if let Some(schema) = &ins.introspection {
                    strip = strip.child(graphql_pill(
                        format!("__schema · {}", schema.total_types),
                        accent_blue_text(),
                    ));
                }
                strip
            })
        }));

    let copy_btn = view()
        .tooltip(ui_tooltip(tr("复制 GraphQL 摘要", "Copy GraphQL summary")))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("复制 GraphQL 摘要", "Copy GraphQL summary"))
                .on_press(move |_: &()| {
                    let lang = ui_lang(langs);
                    if let Some(text) =
                        info.with_untracked(|opt| opt.as_ref().map(|ins| ins.format_summary(lang)))
                    {
                        on_copy(text);
                    }
                })
                .child(control_text(tr("复制摘要", "Copy")).text_color(fg_secondary())),
        );

    ui_row_between()
        .flex_shrink_0()
        .px_3p5()
        .py_2()
        .border_b(move || px(if folded.get() { 0.0 } else { 1.0 }))
        .border_b_color(border_subtle())
        .gap_2()
        .child(fold_toggle)
        .child(copy_btn)
}

/// Collapsible GraphQL AST, variables, selection fields, and `__schema` introspection card.
pub fn graphql_card_view(
    info: Signal<Option<graphql_inspect::GraphqlInspection>>,
    folded: Signal<bool>,
    on_copy: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let header = graphql_header_bar(info, folded, on_copy);
    let body = view()
        .w_full()
        .p_3p5()
        .flex_col()
        .gap_3()
        .child(dynamic(move || {
            let lang = ui_lang(langs);
            info.with(|opt| {
                let Some(ins) = opt.as_ref() else {
                    return view();
                };
                let mut col = ui_col().w_full().gap_2p5();
                for (idx, op) in ins.operations.iter().enumerate() {
                    col = col.child(render_operation_block(idx, ins.is_batch, op, lang));
                }
                if let Some(schema) = &ins.introspection {
                    col = col.child(render_introspection_block(schema, lang));
                }
                col
            })
        }));

    collapsible()
        .open(move || !folded.get())
        .reveal(true)
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_card())
        .shadow_xs()
        .overflow_hidden()
        .content(body)
        .child(header)
}
