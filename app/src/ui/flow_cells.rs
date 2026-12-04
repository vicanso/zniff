#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy)]
struct CellCtx {
    rows: Signal<Vec<Arc<RowLine>>>,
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
        Self {
            rows,
            selected,
            baseline,
            columns,
            index,
        }
    }

    fn text(self, get: fn(&RowLine) -> SharedString) -> SharedString {
        self.rows
            .with(|rows| rows.get(self.index).map(|r| get(r)).unwrap_or_default())
    }

    fn tip_text(self, get: fn(&RowLine) -> String) -> String {
        self.rows
            .with(|rows| rows.get(self.index).map(|r| get(r)).unwrap_or_default())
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
    let i = cell.row as usize;
    match cell.key.as_ref() {
        "id" => id_cell(rows, selected, baseline, columns, i).into_element(),
        "method" => method_cell(rows, selected, baseline, columns, i).into_element(),
        "path" => path_cell(
            rows,
            selected,
            baseline,
            columns,
            effective_filter,
            hover,
            i,
        )
        .into_element(),
        "status" => status_cell(rows, selected, baseline, columns, i).into_element(),
        "protocol" => protocol_cell(rows, selected, baseline, columns, i).into_element(),
        "gap" => time_cell(rows, selected, baseline, columns, hover, i).into_element(),
        "elapsed" => elapsed_cell(rows, selected, baseline, columns, i).into_element(),
        "host" => host_cell(rows, selected, baseline, columns, hover, i).into_element(),
        "client_ip" => client_ip_cell(rows, selected, baseline, columns, hover, i).into_element(),
        "size" => size_cell(rows, selected, baseline, columns, i).into_element(),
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
        .h(px(28.0))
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

pub(crate) fn row_edge_mark(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    index: usize,
) -> AdaptiveColor {
    match rows.with(|rows| rows.get(index).map(|r| (r.id, r.is_marker))) {
        Some((id, _)) if selected.get() == Some(id) => accent_blue(),
        Some((_, true)) => accent_blue_border(),
        Some((id, _)) if baseline.get() == Some(id) => baseline_mark(),
        _ => AdaptiveColor::TRANSPARENT,
    }
}

fn marker_row_color(
    rows: Signal<Vec<Arc<RowLine>>>,
    index: usize,
    active: AdaptiveColor,
) -> AdaptiveColor {
    ui_pick(
        rows.with(|rows| rows.get(index).is_some_and(|r| r.is_marker)),
        active,
        AdaptiveColor::TRANSPARENT,
    )
}

fn cell_frame(ctx: CellCtx, col: ListColumn, align_right: bool) -> View {
    let v = ui_row()
        .size_full()
        .min_w(px(0.0))
        .bg(move || marker_row_color(ctx.rows, ctx.index, accent_blue_soft()))
        .border_t_1()
        .border_b_1()
        .border_t_color(move || marker_row_color(ctx.rows, ctx.index, accent_blue_border()))
        .border_b_color(move || marker_row_color(ctx.rows, ctx.index, accent_blue_border()))
        .pl(move || column_cell_pad_left(col, ctx.columns.get()))
        .pr(move || column_pad_right(Some(col), align_right, ctx.columns.get()))
        .border_l(move || {
            ui_pick(
                ctx.columns.get().first_visible() == Some(col),
                px(2.0),
                px(0.0),
            )
        })
        .border_l_color(move || row_edge_mark(ctx.rows, ctx.selected, ctx.baseline, ctx.index))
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
        ctx.tip_text(tip)
    })
}

pub(crate) fn method_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    let ctx = CellCtx::new(rows, selected, baseline, columns, index);
    cell_frame(ctx, ListColumn::Method, false)
        .child(
            ui_row()
                .w(px(10.0))
                .h_full()
                .flex_shrink_0()
                .justify_center()
                .child(when(
                    move || rows.with(|rows| rows.get(index).is_some_and(|r| r.pinned)),
                    || {
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(accent_blue())
                    },
                )),
        )
        .child(
            view()
                .px(px(5.0))
                .py_0p5()
                .rounded(px(RADIUS_SM))
                .bg(move || {
                    rows.with(|r| {
                        r.get(index)
                            .map(|row| {
                                ui_pick(row.is_marker, accent_blue(), method_bg(&row.method))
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
                            rows.with(|r| {
                                r.get(index)
                                    .map(|row| {
                                        ui_pick(
                                            row.is_marker,
                                            fg_on_accent(),
                                            method_fg(&row.method),
                                        )
                                    })
                                    .unwrap_or_else(fg_secondary)
                            })
                        }),
                ),
        )
}

pub(crate) fn id_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    simple_cell(
        CellCtx::new(rows, selected, baseline, columns, index),
        ListColumn::Id,
        false,
        fg_muted(),
        true,
        |r| {
            if r.is_marker {
                SharedString::new_static("—")
            } else {
                SharedString::from(r.id.to_string())
            }
        },
    )
}

pub(crate) fn status_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    let (ctx, langs) = (
        CellCtx::new(rows, selected, baseline, columns, index),
        ui_langs(),
    );
    let txt = cell_mono(move || {
        let lang = ui_lang(langs);
        rows.with(|r| {
            r.get(index)
                .map(|row| list_status_for_row(row, lang))
                .unwrap_or_default()
        })
    })
    .tabular_nums()
    .font_weight(FontWeight::SEMIBOLD)
    .text_color(move || {
        rows.with(|r| {
            r.get(index)
                .map(|row| {
                    if row.tunnel_open {
                        accent_blue_text()
                    } else if row.tunnel_passthrough {
                        fg_secondary()
                    } else {
                        http_status_fg(row.status, row.failed)
                    }
                })
                .unwrap_or_else(fg_muted)
        })
    });
    cell_frame(ctx, ListColumn::Status, false).child(txt)
}

pub(crate) fn time_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    hover: CellHover,
    index: usize,
) -> impl IntoElement {
    let ctx = CellCtx::new(rows, selected, baseline, columns, index);
    with_cell_hover(
        simple_cell(ctx, ListColumn::Gap, true, fg_muted(), true, |r| {
            r.time.clone()
        }),
        hover,
        move || ctx.tip_text(RowLine::clock_label),
    )
}

pub(crate) fn elapsed_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    let ctx = CellCtx::new(rows, selected, baseline, columns, index);
    let txt = cell_mono(move || ctx.text(|r| r.elapsed.clone()))
        .tabular_nums()
        .text_color(move || {
            ui_pick(
                rows.with(|r| r.get(index).is_some_and(|row| row.elapsed_slow)),
                status_warn_fg(),
                fg_muted(),
            )
        });
    cell_frame(ctx, ListColumn::Elapsed, true).child(txt)
}

pub(crate) fn host_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    hover: CellHover,
    index: usize,
) -> impl IntoElement {
    ellip_hover_cell(
        CellCtx::new(rows, selected, baseline, columns, index),
        ListColumn::Host,
        hover,
        |r| r.host.clone(),
        |r| r.host.to_string(),
    )
}

pub(crate) fn client_ip_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    hover: CellHover,
    index: usize,
) -> impl IntoElement {
    ellip_hover_cell(
        CellCtx::new(rows, selected, baseline, columns, index),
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

pub(crate) fn protocol_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    simple_cell(
        CellCtx::new(rows, selected, baseline, columns, index),
        ListColumn::Protocol,
        false,
        fg_secondary(),
        false,
        |r| r.protocol.clone(),
    )
}

pub(crate) fn size_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    index: usize,
) -> impl IntoElement {
    simple_cell(
        CellCtx::new(rows, selected, baseline, columns, index),
        ListColumn::Size,
        true,
        fg_muted(),
        true,
        |r| r.size.clone(),
    )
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
    let (cols, eff_filter) = (ctx.columns.get(), effective_filter.get());
    let (shown_display, tip_display) = (
        effective_path_display(cols, &eff_filter),
        effective_path_hover_display(cols, &eff_filter),
    );
    ctx.rows.with(|rows| {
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
            target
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
            && full == shown
            && shown.chars().count() <= 18
        {
            String::new()
        } else {
            full
        }
    })
}

pub(crate) fn path_cell(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    columns: Signal<ListColumns>,
    effective_filter: Signal<String>,
    hover: CellHover,
    index: usize,
) -> impl IntoElement {
    let (ctx, langs) = (
        CellCtx::new(rows, selected, baseline, columns, index),
        ui_langs(),
    );
    let frame = cell_frame(ctx, ListColumn::Path, false)
        .child(when(
            move || rows.with(|r| r.get(index).is_some_and(|row| !row.relay_short.is_empty())),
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
            move || rows.with(|r| r.get(index).is_some_and(|row| !row.rule_marker.is_empty())),
            move || {
                path_badge_pill(5.0).child(icon::glyph_strip(
                    move || scaled_px(12.0).0,
                    move || scaled_px(3.5).0,
                    move || {
                        rows.with(|r| {
                            r.get(index)
                                .map(|row| rule_marker_glyphs(&row.rule_marker))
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
                rows.with(|r| {
                    r.get(index)
                        .map(|row| row_target_display(row, display))
                        .unwrap_or_default()
                })
            })
            .flex_1()
            .text_overflow(move || columns.get().ellipsize_mode())
            .text_color(move || {
                rows.with(|r| match r.get(index) {
                    Some(row) if row.is_marker => accent_blue_text(),
                    Some(row) if row.failed => status_err_fg(),
                    _ => fg_secondary(),
                })
            }),
        );
    with_cell_hover(frame, hover, move || {
        path_hover_text(ctx, effective_filter, langs)
    })
}

pub(crate) fn row_target_text(row: &RowLine, display: EffectivePathDisplay) -> &str {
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

pub(crate) fn row_target_display(row: &RowLine, display: EffectivePathDisplay) -> String {
    if row.is_marker {
        return format!("── {} ──", row.path);
    }
    let base = row_target_text(row, display);
    if row.comment.is_empty() {
        base.to_string()
    } else {
        format!("{base} · #{}", row.comment)
    }
}

fn scaled_tooltip_content(zh: &'static str, en: &'static str) -> View {
    ui_tooltip_surface(
        text(tr(zh, en))
            .text_size(move || scaled_px(TEXT_SM))
            .text_color(fg_primary()),
    )
}

pub(crate) fn label_tip(zh: &'static str, en: &'static str) -> impl IntoTooltip {
    tooltip().child(scaled_tooltip_content(zh, en))
}

/// Hover tooltip disabled while `open` is true so an open popup's trigger hint
/// neither overlaps the popup nor consumes its first `Escape` key press.
pub(crate) fn label_tip_unless(
    open: Signal<bool>,
    zh: &'static str,
    en: &'static str,
) -> impl IntoTooltip {
    tooltip()
        .disabled(move || open.get())
        .child(scaled_tooltip_content(zh, en))
}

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

/// Opts an outer `scroll()`'s content subtree out of `nsh-core` 0.5's `cull_scope`
/// and `pace::sight` deferral.
///
/// With `content_culling: true` (enabled on macOS, Linux, and Windows in `nsh` 0.5),
/// nodes mounted inside a `scroll()` via `sync_culled` or `sync_paced` go through
/// `ensure_created -> mount_state`, where `mount_state` omits `dirty::VIEW_PROPS` when
/// `node.props.is_none()` even if `node.class_pointer != PointerEvents::Auto`. For
/// `editor()` (whose `Layer::Paint` overlay covers `vscroll` with
/// `.pointer_events(PointerEvents::None)`) and `diff_view()`, missing `ViewProps` leaves
/// the paint overlay at `PointerEvents::Auto` natively, intercepting wheel/trackpad and
/// pointer hit-tests so scrolling falls through to the outer `scroll()`. Recording an
/// identity `translate_x(px(0.0))` op makes `cull_scope` return `None` and `pace::sight`
/// return `0.0` (immediate creation even below the fold) while `Transform::is_identity()`
/// stays `true` (so native backends allocate no layer transform matrix).
pub(crate) fn uncull_nested_scroll(el: View) -> View {
    el.translate_x(px(0.0))
}

/// Ensures class-driven `pointer_events` (`PointerEvents::None` / `BoxNone`) on internal
/// child overlays of `editor()` and `diff_view()` are emitted as `MountItem::ViewProps`
/// even when `pace_hold` (`PACE_AFTER = 64`) defers view creation inside a `scroll()`.
///
/// Starting the wrapper at `PointerEvents::None` keeps descendant `Layer::Paint` nodes at
/// `class_pointer == PointerEvents::Auto` (`blocked = true` in `update_pointer_events`)
/// during initial creation; flipping to `PointerEvents::Auto` on first layout (once
/// `sync_culled` / `sync_paced` has created the native views) transitions `Layer::Paint`
/// to `PointerEvents::None` while `created == true`, guaranteeing `MountItem::ViewProps`.
pub(crate) fn guard_culled_pointer_events(el: View) -> View {
    let ready = signal(false);
    el.pointer_events(move || ui_pick(ready.get(), PointerEvents::Auto, PointerEvents::None))
        .on_layout(move |_: &Bounds<Points>| {
            if !ready.get_untracked() {
                ready.set(true);
            }
        })
}
