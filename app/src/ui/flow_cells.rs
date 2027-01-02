#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct PtrEqRow(pub(crate) Arc<RowLine>);

impl PartialEq for PtrEqRow {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Copy)]
struct CellCtx {
    rows: Signal<Vec<Arc<RowLine>>>,
    row: Memo<Option<PtrEqRow>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
}

impl CellCtx {
    fn new(
        rows: Signal<Vec<Arc<RowLine>>>,
        selected: Signal<Option<u64>>,
        baseline: Signal<Option<u64>>,
        columns: Signal<ListColumns>,
        index: usize,
    ) -> Self {
        let row = computed(move || rows.with(|rows| rows.get(index).cloned().map(PtrEqRow)));
        Self {
            rows,
            row,
            selected,
            baseline,
            columns,
            index,
        }
    }

    fn text(self, get: fn(&RowLine) -> SharedString) -> SharedString {
        self.row
            .with(|slot| slot.as_ref().map(|r| get(&r.0)).unwrap_or_default())
    }

    fn tip_text(self, get: fn(&RowLine) -> String) -> String {
        self.row
            .with(|slot| slot.as_ref().map(|r| get(&r.0)).unwrap_or_default())
    }

    fn hover_text(self, get: fn(&RowLine) -> String) -> String {
        self.rows
            .with_untracked(|rows| rows.get(self.index).map(|r| get(r)).unwrap_or_default())
    }
}

pub(crate) fn flow_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    effective_filter: Signal<String>,
    hover: CellHover,
    cell: &DataTableCell,
) -> AnyElement {
    let ctx = CellCtx::new(rows, selected, baseline, columns, cell.row as usize);
    match cell.key.as_ref() {
        "id" => id_cell_ctx(ctx).into_element(),
        "method" => method_cell_ctx(ctx).into_element(),
        "path" => path_cell_ctx(ctx, effective_filter, hover).into_element(),
        "status" => status_cell_ctx(ctx, hover).into_element(),
        "protocol" => protocol_cell_ctx(ctx).into_element(),
        "gap" => time_cell_ctx(ctx, hover).into_element(),
        "elapsed" => elapsed_cell_ctx(ctx).into_element(),
        "host" => host_cell_ctx(ctx, hover).into_element(),
        "client_ip" => client_ip_cell_ctx(ctx, hover).into_element(),
        "size" => size_cell_ctx(ctx).into_element(),
        _ => view().into_element(),
    }
}

pub(crate) fn column_pad_right(
    column: Option<ListColumn>,
    align_right: bool,
    columns: ListColumns,
) -> Points {
    let base = match column {
        Some(ListColumn::Method) => 2.0,
        _ if align_right => 6.0,
        _ => 4.0,
    };
    px(base
        + if column.is_some() && columns.last_visible() == column {
            8.0
        } else {
            0.0
        })
}

pub(crate) fn column_header_pad_left(column: Option<ListColumn>, columns: ListColumns) -> Points {
    let first = column == Some(ListColumn::Method)
        || (column.is_some() && columns.first_visible() == column);
    px(if first { LIST_INSET } else { 4.0 })
}

pub(crate) fn column_cell_pad_left(column: ListColumn, columns: ListColumns) -> Points {
    let is_first = columns.first_visible() == Some(column);
    match (column == ListColumn::Method, is_first) {
        (true, true) => px(2.0),
        (true, false) | (false, false) => px(4.0),
        (false, true) => px(LIST_INSET - 2.0),
    }
}

pub(crate) fn flow_header(
    cell: &DataTableHeaderCell,
    columns: Signal<ListColumns>,
    effective_filter: Signal<String>,
    sort: Signal<Option<ListSort>>,
) -> ButtonElement {
    let key = cell.key.to_string();
    let column = ListColumn::from_key(&key);
    let align_right = matches!(key.as_str(), "gap" | "elapsed" | "size");
    let is_sorted = move || column.is_some_and(|col| sort.get().is_some_and(|s| s.column == col));
    let mut row = button()
        .w_full()
        .h(move || scaled_px(28.0))
        .min_w(px(0.0))
        .pl(move || column_header_pad_left(column, columns.get()))
        .pr(move || column_pad_right(column, align_right, columns.get()))
        .gap_0p5()
        .flex_row()
        .items_center()
        .overflow_hidden()
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring);
    if column.is_some() {
        row = row
            .hover(|s| s.bg(bg_control_hover()))
            .active(|s| s.bg(bg_control_active()));
    }
    if align_right {
        row = row.justify_end();
    }
    row.child(
        text(move || -> SharedString {
            let display = effective_path_display(columns.get(), &effective_filter.get());
            flow_column_title(&key, display).into()
        })
        .number_of_lines(1)
        .text_size(move || scaled_px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || ui_pick(is_sorted(), accent_blue_text(), fg_muted())),
    )
    .child(when(is_sorted, move || {
        glyph_px(
            10.0,
            move || {
                ui_pick(
                    sort.get().is_some_and(|s| s.desc),
                    Glyph::Chevron,
                    Glyph::ChevronUp,
                )
            },
            move || color(accent_blue_text()),
        )
    }))
}

pub(crate) fn row_edge_mark_color(
    row: Memo<Option<PtrEqRow>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
) -> AdaptiveColor {
    match row.with(|slot| slot.as_ref().map(|r| (r.0.id, r.0.is_marker, r.0.color))) {
        Some((id, _, _)) if selected.get() == Some(id) => accent_blue(),
        Some((_, true, _)) => accent_blue_border(),
        Some((id, _, _)) if baseline.get() == Some(id) => baseline_mark(),
        Some((_, false, Some(c))) => flow_color_dot(c),
        _ => AdaptiveColor::TRANSPARENT,
    }
}

pub(crate) fn cell_frame_row_bg(
    is_marker: bool,
    row_id: Option<u64>,
    row_color: Option<session::FlowColor>,
    selected: Option<u64>,
) -> AdaptiveColor {
    if is_marker {
        return accent_blue_soft();
    }
    if let Some(color) = row_color
        && (row_id.is_none() || selected != row_id)
    {
        return flow_color_row_bg(color);
    }
    AdaptiveColor::TRANSPARENT
}

fn cell_frame_edge_mark(ctx: CellCtx, col: ListColumn) -> (Memo<bool>, Memo<AdaptiveColor>) {
    let is_first_col = computed(move || ctx.columns.get().first_visible() == Some(col));
    let edge_mark = computed(move || {
        if !is_first_col.get() {
            return AdaptiveColor::TRANSPARENT;
        }
        row_edge_mark_color(ctx.row, ctx.selected, ctx.baseline)
    });
    (is_first_col, edge_mark)
}

fn cell_frame(ctx: CellCtx, col: ListColumn, align_right: bool) -> View {
    let (is_first_col, edge_mark) = cell_frame_edge_mark(ctx, col);
    let is_marker = computed(move || {
        ctx.row
            .with(|slot| slot.as_ref().is_some_and(|r| r.0.is_marker))
    });
    let row_color = computed(move || ctx.row.with(|slot| slot.as_ref().and_then(|r| r.0.color)));
    let row_bg = computed(move || {
        let color = row_color.get();
        let row_id = if !is_marker.get() && color.is_some() {
            ctx.row.with(|slot| slot.as_ref().map(|r| r.0.id))
        } else {
            None
        };
        let sel = if !is_marker.get() && color.is_some() && row_id.is_some() {
            ctx.selected.get()
        } else {
            None
        };
        cell_frame_row_bg(is_marker.get(), row_id, color, sel)
    });
    let v = ui_row()
        .size_full()
        .min_w(px(0.0))
        .bg(move || row_bg.get())
        .border_t_1()
        .border_b_1()
        .border_t_color(move || {
            ui_pick(
                is_marker.get(),
                accent_blue_border(),
                AdaptiveColor::TRANSPARENT,
            )
        })
        .border_b_color(move || {
            ui_pick(
                is_marker.get(),
                accent_blue_border(),
                AdaptiveColor::TRANSPARENT,
            )
        })
        .pl(move || column_cell_pad_left(col, ctx.columns.get()))
        .pr(move || column_pad_right(Some(col), align_right, ctx.columns.get()))
        .border_l(move || ui_pick(is_first_col.get(), px(2.0), px(0.0)))
        .border_l_color(move || edge_mark.get())
        .overflow_hidden();
    if align_right { v.justify_end() } else { v }
}

fn cell_mono(label: impl IntoReactive<SharedString>) -> Text {
    mono(label)
        .min_w(px(0.0))
        .number_of_lines(1)
        .text_overflow(EllipsizeMode::Tail)
        .text_size(move || scaled_px(12.0))
}

fn with_cell_hover(view: View, hover: CellHover, tip: impl Fn() -> String + 'static) -> View {
    view.on_mouse_move(move |ev: &MouseEvent| show_cell_hover(hover, ev, tip()))
        .on_mouse_leave(move |_: &MouseEvent| hide_cell_hover(hover))
}

fn simple_cell(
    ctx: CellCtx,
    col: ListColumn,
    right: bool,
    color: AdaptiveColor,
    tabular: bool,
    get: fn(&RowLine) -> SharedString,
) -> View {
    let txt = cell_mono(move || ctx.text(get)).text_color(color);
    cell_frame(ctx, col, right).child(if tabular { txt.tabular_nums() } else { txt })
}

fn ellip_hover_cell(
    ctx: CellCtx,
    col: ListColumn,
    hover: CellHover,
    get: fn(&RowLine) -> SharedString,
    tip: fn(&RowLine) -> String,
) -> View {
    let txt = cell_mono(move || ctx.text(get))
        .w_full()
        .text_overflow(move || ctx.columns.get().ellipsize_mode())
        .text_color(fg_secondary());
    with_cell_hover(cell_frame(ctx, col, false).child(txt), hover, move || {
        ctx.hover_text(tip)
    })
}

fn method_cell_ctx(ctx: CellCtx) -> View {
    let pinned = computed(move || ctx.row.with(|r| r.as_ref().is_some_and(|row| row.0.pinned)));
    let row_color = computed(move || ctx.row.with(|r| r.as_ref().and_then(|row| row.0.color)));
    cell_frame(ctx, ListColumn::Method, false)
        .child(
            ui_row()
                .w(move || {
                    px(if pinned.get() && row_color.get().is_some() {
                        15.0
                    } else {
                        10.0
                    })
                })
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .gap(px(2.0))
                .child(when(
                    move || pinned.get(),
                    || {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(accent_blue())
                    },
                ))
                .child(when(
                    move || row_color.get().is_some(),
                    move || {
                        view()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(move || {
                                row_color
                                    .get()
                                    .map(flow_color_dot)
                                    .unwrap_or(AdaptiveColor::TRANSPARENT)
                            })
                            .label(move || {
                                row_color
                                    .get()
                                    .map(|c| {
                                        SharedString::from(format!("flow-color-dot:{}", c.as_str()))
                                    })
                                    .unwrap_or_default()
                            })
                    },
                )),
        )
        .child(
            view()
                .px(px(5.0))
                .py_0p5()
                .rounded(px(RADIUS_SM))
                .bg(move || {
                    ctx.row.with(|r| {
                        r.as_ref()
                            .map(|row| {
                                ui_pick(row.0.is_marker, accent_blue(), method_bg(&row.0.method))
                            })
                            .unwrap_or_else(bg_control)
                    })
                })
                .child(
                    mono(move || ctx.text(|r| r.method.clone()))
                        .number_of_lines(1)
                        .text_size(move || scaled_px(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || {
                            ctx.row.with(|r| {
                                r.as_ref()
                                    .map(|row| {
                                        ui_pick(
                                            row.0.is_marker,
                                            fg_on_accent(),
                                            method_fg(&row.0.method),
                                        )
                                    })
                                    .unwrap_or_else(fg_secondary)
                            })
                        }),
                ),
        )
}

fn id_cell_ctx(ctx: CellCtx) -> View {
    simple_cell(ctx, ListColumn::Id, false, fg_muted(), true, |r| {
        if r.is_marker {
            SharedString::new_static("—")
        } else {
            r.id_str.clone()
        }
    })
}

fn status_cell_ctx(ctx: CellCtx, hover: CellHover) -> View {
    let langs = ui_langs();
    let txt = cell_mono(move || {
        let lang = ui_lang(langs);
        ctx.row.with(|r| {
            r.as_ref()
                .map(|row| list_status_for_row(&row.0, lang))
                .unwrap_or_default()
        })
    })
    .tabular_nums()
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(move || {
        ctx.row.with(|r| {
            r.as_ref()
                .map(|row| {
                    if row.0.tunnel_open {
                        accent_blue_text()
                    } else if row.0.tunnel_passthrough {
                        fg_secondary()
                    } else if let Some(code) = row.0.grpc_status {
                        grpc_status_fg(code)
                    } else {
                        http_status_fg(row.0.status, row.0.failed)
                    }
                })
                .unwrap_or_else(fg_muted)
        })
    });
    with_cell_hover(
        cell_frame(ctx, ListColumn::Status, false).child(txt),
        hover,
        move || {
            ctx.hover_text(|row| {
                let Some(code) = row.grpc_status else {
                    return String::new();
                };
                let label = zniff_core::grpc::format_grpc_status_detail(code);
                let http_prefix = row
                    .status
                    .map_or_else(String::new, |s| format!("HTTP {s} · "));
                match row.grpc_message.as_deref().filter(|m| !m.is_empty()) {
                    Some(msg) => format!("{http_prefix}{label}: {msg}"),
                    None => format!("{http_prefix}{label}"),
                }
            })
        },
    )
}

fn time_cell_ctx(ctx: CellCtx, hover: CellHover) -> View {
    with_cell_hover(
        simple_cell(ctx, ListColumn::Gap, true, fg_muted(), true, |r| {
            r.time.clone()
        }),
        hover,
        move || ctx.hover_text(RowLine::clock_label),
    )
}

fn elapsed_cell_ctx(ctx: CellCtx) -> View {
    let txt = cell_mono(move || ctx.text(|r| r.elapsed.clone()))
        .tabular_nums()
        .text_color(move || {
            ui_pick(
                ctx.row
                    .with(|r| r.as_ref().is_some_and(|row| row.0.elapsed_slow)),
                status_warn_fg(),
                fg_muted(),
            )
        });
    cell_frame(ctx, ListColumn::Elapsed, true).child(txt)
}

fn host_cell_ctx(ctx: CellCtx, hover: CellHover) -> View {
    ellip_hover_cell(
        ctx,
        ListColumn::Host,
        hover,
        |r| r.host.clone(),
        |r| r.host.to_string(),
    )
}

fn client_ip_cell_ctx(ctx: CellCtx, hover: CellHover) -> View {
    ellip_hover_cell(
        ctx,
        ListColumn::ClientIp,
        hover,
        |r| r.client_ip.clone(),
        |r| {
            if r.client_ip == "—" {
                String::new()
            } else {
                r.client_ip.to_string()
            }
        },
    )
}

fn protocol_cell_ctx(ctx: CellCtx) -> View {
    simple_cell(
        ctx,
        ListColumn::Protocol,
        false,
        fg_secondary(),
        false,
        |r| r.protocol.clone(),
    )
}

fn size_cell_ctx(ctx: CellCtx) -> View {
    simple_cell(ctx, ListColumn::Size, true, fg_muted(), true, |r| {
        r.size.clone()
    })
}

fn path_badge_pill(px_pad: f32) -> View {
    ui_row()
        .h(move || scaled_px(18.0))
        .mr(px(6.0))
        .px(px(px_pad))
        .rounded(px(RADIUS_SM))
        .flex_shrink_0()
        .justify_center()
        .bg(accent_blue_soft())
}

fn path_hover_text(
    ctx: CellCtx,
    effective_filter: Signal<String>,
    langs: Signal<Option<Lang>>,
) -> String {
    let (cols, eff_filter) = (
        ctx.columns.get_untracked(),
        effective_filter.get_untracked(),
    );
    let (shown_display, tip_display) = (
        effective_path_display(cols, &eff_filter),
        effective_path_hover_display(cols, &eff_filter),
    );
    ctx.rows.with_untracked(|rows| {
        let Some(row) = rows.get(ctx.index) else {
            return String::new();
        };
        let effective = if tip_display == EffectivePathDisplay::FullUrl && row.url.is_empty() {
            EffectivePathDisplay::HostAndPath
        } else {
            tip_display
        };
        let (shown, target) = (
            row_target_display(row, shown_display),
            row_target_display(row, effective),
        );
        let with_relay = if row.relay_short.is_empty() {
            target.to_string()
        } else {
            format!(
                "{} {} · {target}",
                t(ui_lang(langs), "中继", "relay"),
                row.relay_short
            )
        };
        let full = if row.rule_summary.is_empty() {
            with_relay
        } else {
            format!("[{}] {with_relay}", row.rule_summary)
        };
        if !row.is_marker
            && row.relay_short.is_empty()
            && row.rule_summary.is_empty()
            && full == shown.as_ref()
            && shown.chars().count() <= 18
        {
            String::new()
        } else {
            full
        }
    })
}

fn path_cell_ctx(ctx: CellCtx, effective_filter: Signal<String>, hover: CellHover) -> View {
    let langs = ui_langs();
    let columns = ctx.columns;
    let frame = cell_frame(ctx, ListColumn::Path, false)
        .child(when(
            move || {
                ctx.row
                    .with(|r| r.as_ref().is_some_and(|row| !row.0.relay_short.is_empty()))
            },
            move || {
                path_badge_pill(4.0).child(
                    text(move || {
                        format!(
                            "{} {}",
                            t(ui_lang(langs), "中继", "relay"),
                            ctx.tip_text(|r| r.relay_short.clone())
                        )
                    })
                    .number_of_lines(1)
                    .text_size(move || scaled_px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent_blue_text()),
                )
            },
        ))
        .child(when(
            move || {
                ctx.row
                    .with(|r| r.as_ref().is_some_and(|row| !row.0.rule_marker.is_empty()))
            },
            move || {
                path_badge_pill(5.0).child(icon::glyph_strip(
                    move || scaled_px(12.0).0,
                    move || scaled_px(3.5).0,
                    move || {
                        ctx.row.with(|r| {
                            r.as_ref()
                                .map(|row| rule_marker_glyphs(&row.0.rule_marker))
                                .unwrap_or_default()
                        })
                    },
                    || color(accent_blue_text()),
                ))
            },
        ))
        .child(
            cell_mono(move || {
                let display = effective_path_display(columns.get(), &effective_filter.get());
                ctx.row.with(|r| {
                    r.as_ref()
                        .map(|row| row_target_display(&row.0, display))
                        .unwrap_or_default()
                })
            })
            .flex_1()
            .text_overflow(move || columns.get().ellipsize_mode())
            .text_color(move || {
                ctx.row.with(|r| match r.as_ref() {
                    Some(row) if row.0.is_marker => accent_blue_text(),
                    Some(row) if row.0.failed => status_err_fg(),
                    _ => fg_secondary(),
                })
            }),
        );
    with_cell_hover(frame, hover, move || {
        path_hover_text(ctx, effective_filter, langs)
    })
}

#[cfg(test)]
pub(crate) fn path_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    effective_filter: Signal<String>,
    hover: CellHover,
    index: usize,
) -> impl IntoElement {
    path_cell_ctx(
        CellCtx::new(rows, selected, baseline, columns, index),
        effective_filter,
        hover,
    )
}

pub(crate) fn row_target_text(row: &RowLine, display: EffectivePathDisplay) -> &str {
    row_target_shared(row, display).as_str()
}

pub(crate) fn row_target_shared(row: &RowLine, display: EffectivePathDisplay) -> &SharedString {
    match display {
        EffectivePathDisplay::PathOnly => &row.path,
        EffectivePathDisplay::HostAndPath => &row.host_path,
        EffectivePathDisplay::FullUrl => {
            if !row.url.is_empty() {
                &row.url
            } else {
                &row.path
            }
        }
    }
}

pub(crate) fn row_target_display(row: &RowLine, display: EffectivePathDisplay) -> SharedString {
    if row.is_marker {
        return SharedString::from(format!("── {} ──", row.path));
    }
    let base = row_target_shared(row, display);
    if row.comment.is_empty() {
        base.clone()
    } else {
        SharedString::from(format!("{base} · #{}", row.comment))
    }
}

pub(crate) use zniff_ui::primitives::{label_tip, label_tip_unless};

/// The list's one hover bubble. It lives beside the table, not inside a
/// cell: DataTable disposes a cell when the row in that slot changes.
pub(crate) fn cell_tip(full: impl Fn() -> String + 'static) -> impl IntoElement {
    ui_tooltip_surface(
        mono(full)
            .max_w(move || px((window().width.0 - 36.0).clamp(160.0, 396.0)))
            .number_of_lines(8)
            .text_overflow(EllipsizeMode::Tail)
            .text_size(move || scaled_px(12.0))
            .text_color(fg_primary()),
    )
    .max_w(move || px((window().width.0 - 16.0).clamp(180.0, 420.0)))
    .border_color(border_strong())
    .shadow_md()
}

pub(crate) use zniff_ui::primitives::{guard_culled_pointer_events, uncull_nested_scroll};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_target_display_shares_backing_str_and_formats_comments_and_markers() {
        let mut row = super::super::tests_v05::make_row(7, "api.vicanso.dev", "/v1/orders");
        let path_only = row_target_display(&row, EffectivePathDisplay::PathOnly);
        assert_eq!(path_only, "/v1/orders");
        assert_eq!(path_only.as_ptr(), row.path.as_ptr());

        let host_path = row_target_display(&row, EffectivePathDisplay::HostAndPath);
        assert_eq!(host_path, "api.vicanso.dev/v1/orders");
        assert_eq!(host_path.as_ptr(), row.host_path.as_ptr());

        let full_url = row_target_display(&row, EffectivePathDisplay::FullUrl);
        assert_eq!(full_url, "https://api.vicanso.dev/v1/orders");
        assert_eq!(full_url.as_ptr(), row.url.as_ptr());

        row.comment = "retry".to_string();
        assert_eq!(
            row_target_display(&row, EffectivePathDisplay::PathOnly),
            "/v1/orders · #retry"
        );

        row.is_marker = true;
        row.path = "checkout".into();
        assert_eq!(
            row_target_display(&row, EffectivePathDisplay::PathOnly),
            "── checkout ──"
        );
    }

    #[test]
    fn ptr_eq_row_compares_by_arc_pointer_identity() {
        let base = super::super::tests_v05::make_row(1, "api.vicanso.dev", "/v1/ping");
        let a = Arc::new(base.clone());
        let a_clone = Arc::clone(&a);
        let b_same_value = Arc::new(base);
        assert!(PtrEqRow(a) == PtrEqRow(a_clone));
        assert!(PtrEqRow(Arc::clone(&b_same_value)) != PtrEqRow(Arc::new((*b_same_value).clone())));
    }

    #[test]
    fn flow_cell_isolates_unchanged_rows_and_guards_non_first_column_edge_mark() {
        use std::cell::Cell;
        use std::rc::Rc;

        #[component]
        fn FlowCellHarness() -> impl IntoElement {
            super::super::tests_v05::provide_base_contexts(Lang::En);
            let row1 = Arc::new(super::super::tests_v05::make_row(
                1,
                "api.vicanso.dev",
                "/v1/first",
            ));
            let row2 = Arc::new(super::super::tests_v05::make_row(
                2,
                "api.vicanso.dev",
                "/v1/second",
            ));
            let rows = signal(vec![row1, row2]);
            let selected = signal(None::<u64>);
            let baseline = signal(None::<u64>);
            let columns = signal(ListColumns::from_config(&config::Config::default()));
            let effective_filter = signal(String::new());
            let hover = CellHover {
                text: signal(None),
                at: signal(Point::<Points>::default()),
                intent: stored(None),
            };
            let cell_for = |row: u32, key: &'static str| {
                let mut cell = DataTableCell::default();
                cell.row = row;
                cell.key = SharedString::new_static(key);
                cell
            };
            let non_first_ctx = CellCtx::new(rows, selected, baseline, columns, 0);
            let (_, path_edge_mark) = cell_frame_edge_mark(non_first_ctx, ListColumn::Path);
            let path_edge_evals = Rc::new(Cell::new(0_usize));
            let eval_count = Rc::clone(&path_edge_evals);
            let path_edge_tracker = computed(move || {
                let _ = path_edge_mark.get();
                let n = eval_count.get() + 1;
                eval_count.set(n);
                n
            });
            let first_ctx = CellCtx::new(rows, selected, baseline, columns, 0);
            let (_, id_edge_mark) = cell_frame_edge_mark(first_ctx, ListColumn::Id);
            let id_repaint_count = Rc::new(Cell::new(0_usize));
            let id_repaints = Rc::clone(&id_repaint_count);
            let id_edge_tracker = computed(move || {
                let _ = id_edge_mark.get();
                let n = id_repaints.get() + 1;
                id_repaints.set(n);
                n
            });

            view()
                .w(px(400.0))
                .h(px(120.0))
                .flex_col()
                .child(
                    button()
                        .accessibility_label(Some(SharedString::from("APPEND_ROW")))
                        .on_press(move || {
                            rows.update(|list| {
                                list.push(Arc::new(super::super::tests_v05::make_row(
                                    3,
                                    "api.vicanso.dev",
                                    "/v1/third",
                                )));
                            });
                        }),
                )
                .child(
                    button()
                        .accessibility_label(Some(SharedString::from("SELECT_ROW_2")))
                        .on_press(move || selected.set(Some(2))),
                )
                .child(
                    button()
                        .accessibility_label(Some(SharedString::from("SELECT_ROW_1")))
                        .on_press(move || selected.set(Some(1))),
                )
                .child(text(move || {
                    format!("PATH_EDGE_EVALS={}", path_edge_tracker.get())
                }))
                .child(text(move || {
                    format!("ID_REPAINTS={}", id_edge_tracker.get())
                }))
                .child(flow_cell(
                    rows,
                    selected,
                    baseline,
                    columns,
                    effective_filter,
                    hover,
                    &cell_for(0, "id"),
                ))
                .child(flow_cell(
                    rows,
                    selected,
                    baseline,
                    columns,
                    effective_filter,
                    hover,
                    &cell_for(0, "path"),
                ))
        }

        let (mut core, mut tree) = super::super::tests_v05::mount_desktop::<FlowCellHarness>(
            Size::new(px(400.0), px(120.0)),
        );
        assert!(tree.has_text("api.vicanso.dev/v1/first"));
        assert!(tree.has_text("PATH_EDGE_EVALS=1"));
        assert!(tree.has_text("ID_REPAINTS=1"));

        // Appending row 3 keeps row 0's path intact and neither edge_mark re-evaluates!
        assert!(tree.press_label(&mut core, "APPEND_ROW"));
        assert!(tree.has_text("api.vicanso.dev/v1/first"));
        assert!(tree.has_text("PATH_EDGE_EVALS=1"));
        assert!(tree.has_text("ID_REPAINTS=1"));

        // Selecting row 2: non-first column (Path) does NOT re-evaluate; unaffected row 0 (Id) does NOT repaint!
        assert!(tree.press_label(&mut core, "SELECT_ROW_2"));
        assert!(tree.has_text("PATH_EDGE_EVALS=1"));
        assert!(tree.has_text("ID_REPAINTS=1"));

        // Selecting row 1: unaffected non-first Path still 1; row 0 Id repaints once (count=2)!
        assert!(tree.press_label(&mut core, "SELECT_ROW_1"));
        assert!(tree.has_text("PATH_EDGE_EVALS=1"));
        assert!(tree.has_text("ID_REPAINTS=2"));
    }
}
