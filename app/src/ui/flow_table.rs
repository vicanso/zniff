#[allow(unused_imports)]
use super::*;

#[derive(Clone)]
pub(crate) struct NonHttpEmptyHint {
    pub(crate) hidden: Signal<usize>,
    pub(crate) on_show: Rc<dyn Fn()>,
}

#[derive(Clone)]
pub(crate) struct EmptyFilterState {
    pub(crate) effective_filter: Signal<String>,
    pub(crate) main_filter: Signal<String>,
    pub(crate) filter_enabled: Signal<bool>,
    pub(crate) list_filter: Signal<String>,
    pub(crate) diagnosis: Signal<EmptyFilterDiagnosis>,
    pub(crate) running: Signal<bool>,
    pub(crate) non_http: Option<NonHttpEmptyHint>,
    pub(crate) on_clear_primary: Option<Rc<dyn Fn()>>,
}

/// Returns whether `row` lies outside the currently visible `[start, end)` range
/// (or the viewport has not yet reported a non-empty visible range).
pub(crate) fn should_reveal_selected_row(row: u32, visible: DataTableRange) -> bool {
    visible.start >= visible.end || row < visible.start || row >= visible.end
}

/// Builds a controlled `DataTable` selection value.
/// `nsh-base` treats `None` on `.selection(...)` as uncontrolled (leaving the
/// previous highlight intact), so clearing requires `Some(DataTableSelection::default())`.
pub(crate) fn table_selection_for_row(row: Option<usize>) -> Option<DataTableSelection> {
    let mut selection = DataTableSelection::default();
    selection.row = row.map(|r| r as u32);
    Some(selection)
}

pub(crate) fn list_empty_subtitle(lang: Lang, filtered: bool, running: bool) -> &'static str {
    if filtered {
        t(lang, "试试调整上方的过滤关键词", "Try a different filter")
    } else if running {
        t(
            lang,
            "正在监听，等待 HTTP(S) 请求",
            "Listening, waiting for HTTP(S) traffic",
        )
    } else {
        t(
            lang,
            "点击右上角「开始」捕获 HTTP(S) 请求",
            "Press Start to capture HTTP(S)",
        )
    }
}

fn empty_subtitle_text(
    filter: Signal<String>,
    non_http: Option<NonHttpEmptyHint>,
    diagnosis: Signal<EmptyFilterDiagnosis>,
    running: Signal<bool>,
) -> SharedString {
    let lang = ui_lang(ui_langs());
    let filtered = !filter.get().trim().is_empty();
    let hidden = non_http.as_ref().map_or(0, |h| h.hidden.get());
    if hidden > 0 {
        return match (filtered, lang) {
            (true, Lang::Zh) => format!("有 {hidden} 条匹配的非 HTTP（TCP/TLS）连接当前被开关隐藏"),
            (true, Lang::En) => {
                format!("{hidden} matching non-HTTP (TCP/TLS) connections are hidden by the toggle")
            }
            (false, Lang::Zh) => format!("已捕获 {hidden} 条非 HTTP（TCP/TLS）连接，当前已隐藏"),
            (false, Lang::En) => {
                format!("{hidden} non-HTTP (TCP/TLS) connections captured (currently hidden)")
            }
        }
        .into();
    }
    if filtered && let Some(diag) = diagnosis.with(|d| format_empty_filter_diagnosis(lang, d)) {
        return diag.into();
    }
    list_empty_subtitle(lang, filtered, running.get()).into()
}

fn empty_action_button(
    accent: bool,
    label: impl IntoReactive<SharedString>,
    a11y: impl Fn() -> Option<SharedString> + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Secondary, ControlSize::Md)
        .px_3()
        .border_1()
        .border_color(ui_pick(accent, accent_blue_border(), border_control()))
        .bg(ui_pick(accent, accent_blue_soft(), bg_control()))
        .hover(move |s| {
            s.bg(ui_pick(
                accent,
                accent_blue_soft_hover(),
                bg_control_hover(),
            ))
        })
        .accessibility_label(a11y)
        .on_press(on_press)
        .child(
            control_text(label)
                .text_size(px(TEXT_SM))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(ui_pick(accent, accent_blue_text(), fg_secondary())),
        )
}

fn empty_actions_row(state: EmptyFilterState) -> View {
    let (filter, main_filter, filter_enabled, list_filter) = (
        state.effective_filter,
        state.main_filter,
        state.filter_enabled,
        state.list_filter,
    );
    let (non_http_cond, non_http_btn, on_clear) = (
        state.non_http.clone(),
        state.non_http,
        state.on_clear_primary,
    );
    ui_row()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .mt_2()
        .child(when(
            move || non_http_cond.as_ref().is_some_and(|h| h.hidden.get() > 0),
            move || {
                let hint = non_http_btn.clone().expect("non_http hint present");
                let (hidden, on_show) = (hint.hidden, hint.on_show);
                let label = move || -> SharedString {
                    let count = hidden.get();
                    match ui_lang(ui_langs()) {
                        Lang::Zh => format!("显示非 HTTP（{count}）").into(),
                        Lang::En => format!("Show Non-HTTP ({count})").into(),
                    }
                };
                empty_action_button(true, label, move || Some(label()), move || on_show())
            },
        ))
        .child(when(
            move || !filter.get().trim().is_empty(),
            move || {
                let cb = on_clear.clone();
                empty_action_button(
                    true,
                    tr("清空过滤", "Clear filter"),
                    tr_opt("清空过滤", "Clear filter"),
                    move || {
                        if !list_filter.get_untracked().is_empty() {
                            list_filter.set(String::new());
                        }
                        if filter_enabled.get_untracked()
                            && !main_filter.get_untracked().trim().is_empty()
                        {
                            main_filter.set(String::new());
                            if let Some(ref on_clear) = cb {
                                on_clear();
                            }
                        }
                    },
                )
            },
        ))
        .child(when(
            move || filter_enabled.get() && !main_filter.get().trim().is_empty(),
            move || {
                empty_action_button(
                    false,
                    tr("暂停主过滤", "Pause primary filter"),
                    tr_opt("暂停主过滤", "Pause primary filter"),
                    move || filter_enabled.set(false),
                )
            },
        ))
}

pub(crate) fn list_empty(state: EmptyFilterState) -> impl IntoElement {
    let (filter, diagnosis, running) = (state.effective_filter, state.diagnosis, state.running);
    let (non_http_sub, non_http_vis) = (state.non_http.clone(), state.non_http.clone());
    let actions_state = state;

    ui_col()
        .w_full()
        .items_center()
        .justify_center()
        .gap_1p5()
        .px_6()
        .py_6()
        .child(glyph_px(28.0, || Glyph::List, || color(fg_muted())))
        .child(
            text(move || -> SharedString {
                let (zh, en) = if filter.get().trim().is_empty() {
                    ("还没有流量", "No traffic yet")
                } else {
                    ("没有匹配的流量", "No matching traffic")
                };
                t(ui_lang(ui_langs()), zh, en).into()
            })
            .text_center()
            .text_size(px(TEXT_MD))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(fg_secondary()),
        )
        .child(
            text(move || empty_subtitle_text(filter, non_http_sub.clone(), diagnosis, running))
                .text_center()
                .text_size(px(TEXT_SM))
                .text_color(fg_muted()),
        )
        .child(when(
            move || {
                !filter.get().trim().is_empty()
                    || non_http_vis.as_ref().is_some_and(|h| h.hidden.get() > 0)
            },
            move || empty_actions_row(actions_state.clone()),
        ))
}

#[derive(Clone, Copy)]
pub(crate) struct FlowTableLayout {
    pub(crate) mode: Signal<config::LayoutMode>,
    pub(crate) list_width: Signal<f32>,
    pub(crate) sidebar_width: Signal<f32>,
    pub(crate) sidebar_collapsed: Signal<bool>,
    pub(crate) slot_width: Option<Signal<f32>>,
}

impl FlowTableLayout {
    pub(crate) fn from_profiles(profiles: ProfileSignals) -> Self {
        Self {
            mode: profiles.layout_mode,
            list_width: profiles.list_width,
            sidebar_width: profiles.sidebar_width,
            sidebar_collapsed: profiles.sidebar_collapsed,
            slot_width: use_context::<FlowListSlotSizing>().map(|s| s.slot_width),
        }
    }

    pub(crate) fn available_width(self, window_w: f32) -> f32 {
        if let Some(sig) = self.slot_width {
            let w = sig.get();
            if w > 0.0 {
                return w;
            }
        }
        match self.mode.get() {
            config::LayoutMode::TopBottom => window_w,
            config::LayoutMode::Split => {
                let collapsed =
                    sidebar_effectively_collapsed(self.sidebar_collapsed.get(), window_w);
                let sidebar_px = effective_sidebar_px(
                    config::LayoutMode::Split,
                    self.sidebar_width.get(),
                    collapsed,
                );
                clamp_list_px_for_layout(
                    self.list_width.get(),
                    window_w,
                    config::LayoutMode::Split,
                    sidebar_px,
                )
            }
        }
    }
}

fn anchored_menu_overlay(
    open: Signal<bool>,
    at: Signal<Point<Points>>,
    build_child: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Always,
        move || open.set(false),
    );
    when(
        move || open.get(),
        move || {
            overlay()
                .anchor_point(at)
                .placement(Placement::Bottom)
                .align(Align::Start)
                .offset(px(4.0))
                .margin(px(8.0))
                .on_press_outside(move |_: &Point<Points>| open.set(false))
                .on_cancel(move || open.set(false))
                .child(build_child())
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn list_menu(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    paused: Signal<Option<(u64, BreakSide)>>,
    compose: Compose,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    controls: Arc<Controls>,
    empty_state: EmptyFilterState,
    shown: Shown,
    baseline: Signal<Option<u64>>,
    profiles: ProfileSignals,
    picked: Signal<Option<u64>>,
    menu_open: Signal<bool>,
    menu_at: Signal<Point<Points>>,
) -> impl IntoElement {
    let header_menu = signal(false);
    let (header_controls, row_controls, list_filter) =
        (controls.clone(), controls.clone(), empty_state.list_filter);
    let table_layout = FlowTableLayout::from_profiles(profiles);
    // The table is a direct flex child. Wrapping it in `context_menu` gave
    // that component a content-sized root, so the rows collapsed to nothing
    // while the toolbar count still updated.
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(flow_table(
            rows,
            selected,
            baseline,
            compose,
            columns,
            sort,
            controls,
            empty_state,
            table_layout,
            picked,
            menu_open,
            header_menu,
            menu_at,
        ))
        .child(anchored_menu_overlay(menu_open, menu_at, move || {
            row_context_menu(
                picked,
                selected,
                paused,
                compose,
                row_controls.clone(),
                list_filter,
                shown,
                baseline,
                profiles,
                menu_open,
            )
            .into_element()
        }))
        .child(anchored_menu_overlay(header_menu, menu_at, move || {
            column_picker_panel(columns, header_controls.clone(), profiles, selected).into_element()
        }))
}

#[derive(Clone, Copy)]
struct TableCtx {
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    compose: Compose,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    filter: Signal<String>,
    table_layout: FlowTableLayout,
    widths: Signal<HashMap<String, u32>>,
    widths_tb: Signal<HashMap<String, u32>>,
    picked: Signal<Option<u64>>,
    menu_open: Signal<bool>,
    header_menu: Signal<bool>,
    menu_at: Signal<Point<Points>>,
    hover: CellHover,
    follow: Stored<bool>,
    followed_count: Stored<u32>,
    save_job: Stored<Option<Spawned<()>>>,
    table: ComponentRef<DataTable>,
}

fn find_row_index(rows: &[Arc<RowLine>], id: u64, sort: Option<ListSort>) -> Option<usize> {
    match sort {
        None
        | Some(ListSort {
            column: ListColumn::Id,
            desc: false,
        }) => rows.binary_search_by_key(&id, |row| row.id).ok(),
        Some(ListSort {
            column: ListColumn::Id,
            desc: true,
        }) => rows.binary_search_by(|row| id.cmp(&row.id)).ok(),
        Some(_) => rows.iter().position(|row| row.id == id),
    }
}

fn bind_table_effects(ctx: TableCtx) {
    effect(move || {
        if !ctx.menu_open.get()
            && !ctx.header_menu.get()
            && let Some(api) = ctx.table.api::<DataTableApi>()
        {
            untracked(|| api.clear_menu_target());
        }
    });
    // Keep keyboard/programmatic selection inside the visible viewport, and clear
    // the native DataTable highlight whenever `selected` is cleared or filtered out.
    // Reading `rows` untracked ensures incoming traffic does not yank manual scroll.
    effect(move || {
        let clear = || {
            if let Some(api) = ctx.table.api::<DataTableApi>() {
                untracked(|| api.select(None));
            }
        };
        let Some(id) = ctx.selected.get() else {
            clear();
            return;
        };
        let sort = ctx.sort.get_untracked();
        let (idx, count) = ctx.rows.with_untracked(|rows| {
            (
                find_row_index(rows, id, sort).map(|i| i as u32),
                rows.len() as u32,
            )
        });
        let Some(idx) = idx else {
            clear();
            return;
        };
        if let Some(api) = ctx.table.api::<DataTableApi>() {
            untracked(|| {
                if should_reveal_selected_row(idx, api.visible_rows()) {
                    ctx.follow.replace(idx.saturating_add(1) >= count);
                }
                api.select(table_selection_for_row(Some(idx as usize)));
            });
        }
    });
}

fn build_table_columns(ctx: TableCtx) -> Vec<DataTableColumn> {
    let shown = ctx.columns.get();
    let display = effective_path_display(shown, &ctx.filter.get());
    let is_tb = ctx.table_layout.mode.get() == config::LayoutMode::TopBottom;
    let text_scale = zniff_ui::appearance::ui_zoom_scale();
    let widths = untracked(|| ui_pick(is_tb, ctx.widths_tb, ctx.widths).get());
    let mut built = flow_table_columns_for_layout_scaled(
        shown,
        &widths,
        is_tb,
        ctx.table_layout.available_width(window().width.0),
        text_scale,
    );
    for col in &mut built {
        let key = col.key.to_string();
        col.title = Some(flow_column_title(&key, display).into());
    }
    built
}

fn handle_context_menu(ctx: TableCtx, ev: &DataTableContextMenu, blur: &Rc<dyn Fn()>) {
    blur();
    ctx.hover.text.set(None);
    ctx.menu_at.set(Point { x: ev.x, y: ev.y });
    if let Some(row) = ev.row {
        ctx.header_menu.set(false);
        ctx.picked
            .set(ctx.rows.with(|rows| rows.get(row as usize).map(|r| r.id)));
        ctx.menu_open.set(true);
    } else {
        ctx.menu_open.set(false);
        ctx.header_menu.set(true);
    }
}

fn handle_visible_rows_change(ctx: TableCtx, range: &DataTableRange) {
    ctx.hover.text.set(None);
    let count = ctx.rows.with(Vec::len) as u32;
    let auto_follow = matches!(
        ctx.sort.get_untracked(),
        None | Some(ListSort {
            column: ListColumn::Id,
            desc: false
        })
    );
    if count == 0 {
        ctx.follow.replace(auto_follow);
        ctx.followed_count.replace(0);
        return;
    }
    let near = auto_follow && range.end.saturating_add(1) >= count;
    if auto_follow && ctx.follow.get() && count > ctx.followed_count.get() {
        ctx.followed_count.replace(count);
        if !near && let Some(api) = ctx.table.api::<DataTableApi>() {
            api.scroll_to_row(count - 1, Some(false));
        }
        return;
    }
    if !auto_follow {
        ctx.followed_count.replace(count);
    }
    ctx.follow.replace(near);
}

fn handle_column_resize(ctx: TableCtx, controls: &Arc<Controls>, event: &DataTableEvent) {
    let DataTableEvent::ColumnResize(key, width) = event else {
        return;
    };
    let Some(limit) = config::column_width_limit(key.as_ref()) else {
        return;
    };
    let metric_scale = if ListColumn::from_key(key.as_ref()).is_some_and(is_zoom_scaled_column) {
        untracked(zniff_ui::appearance::ui_zoom_scale).clamp(1.0, 1.6)
    } else {
        1.0
    };
    let px = ((width.0 / metric_scale).round() as u32).clamp(limit.min, limit.max);
    let is_tb = ctx.table_layout.mode.get() == config::LayoutMode::TopBottom;
    let target_widths = ui_pick(is_tb, ctx.widths_tb, ctx.widths);
    target_widths.update(|map| {
        if px == limit.default {
            map.remove(key.as_ref());
        } else {
            map.insert(key.to_string(), px);
        }
    });
    let controls = controls.clone();
    ctx.save_job
        .replace(Some(set_timeout(Duration::from_millis(300), move || {
            let map = target_widths.get();
            ui_save_pref(&controls, PrefName::List, |cfg| {
                if is_tb {
                    cfg.column_widths_top_bottom = map;
                } else {
                    cfg.column_widths = map;
                }
            });
        })));
}

fn handle_selection_change(ctx: TableCtx, sel: &Option<DataTableSelection>, blur: &Rc<dyn Fn()>) {
    blur();
    let next = sel
        .and_then(|s| s.row)
        .and_then(|r| ctx.rows.with(|rows| rows.get(r as usize).map(|row| row.id)));
    if ctx.selected.get() != next {
        reset_compose(ctx.compose);
        ctx.selected.set(next);
    }
}

fn handle_column_move(ctx: TableCtx, controls: &Controls, mv: &DataTableColumnMove) {
    let current = ctx.columns.get();
    let next = current.apply_visible_order(&mv.order);
    if next != current {
        ctx.columns.set(next);
        ui_save_pref(controls, PrefName::List, |cfg| next.write(cfg));
    }
}

fn make_table_blur(table: ComponentRef<DataTable>) -> Rc<dyn Fn()> {
    let blur_job = stored(None::<Spawned<()>>);
    // A click focuses the table, and its arrow keys would step the row again
    // on top of the window's. Take the keys back, including after the click's
    // own focus lands.
    Rc::new(move || {
        if let Some(api) = table.api::<DataTableApi>() {
            api.blur();
        }
        blur_job.replace(Some(set_timeout(Duration::from_millis(0), move || {
            if let Some(api) = table.api::<DataTableApi>() {
                api.blur();
            }
        })));
    })
}

fn mount_data_table(
    ctx: TableCtx,
    blur_table: Rc<dyn Fn()>,
    controls: Arc<Controls>,
    empty_state: EmptyFilterState,
) -> impl IntoElement {
    let (bh, bp, bm, bs) = (
        Rc::clone(&blur_table),
        Rc::clone(&blur_table),
        Rc::clone(&blur_table),
        blur_table,
    );
    let (move_c, resize_c) = (controls.clone(), controls);
    data_table()
        .component_ref(&ctx.table)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .classes(flow_table_classes())
        .columns(move || build_table_columns(ctx))
        .data(DataTableRows::default())
        .row_count(move || Some(ctx.rows.with(Vec::len) as u32))
        .row_height(move || scaled_px(34.0))
        .header_height(move || scaled_px(28.0))
        .font_size(move || scaled_px(12.0))
        .row_header(false)
        .column_selectable(false)
        .cell_selectable(false)
        .movable_columns(true)
        .loop_selection(false)
        .stripe(true)
        .selection(move || {
            let Some(sel_id) = ctx.selected.get() else {
                return table_selection_for_row(None);
            };
            let sort = ctx.sort.get_untracked();
            table_selection_for_row(ctx.rows.with(|r| find_row_index(r, sel_id, sort)))
        })
        .render_cell(move |cell: &DataTableCell| {
            flow_cell(
                ctx.rows,
                ctx.selected,
                ctx.baseline,
                ctx.columns,
                ctx.filter,
                ctx.hover,
                cell,
            )
        })
        .render_header_cell(move |cell: &DataTableHeaderCell| {
            let bh = Rc::clone(&bh);
            let col = ListColumn::from_key(cell.key.as_ref());
            flow_header(cell, ctx.columns, ctx.filter, ctx.sort).on_press(move || {
                if let Some(col) = col {
                    ctx.sort.set(ListSort::toggle(ctx.sort.get(), col));
                }
                bh();
            })
        })
        .empty(list_empty(empty_state))
        .on_row_press(move |_: &DataTablePress| bp())
        .on_selection_change(move |sel: &Option<DataTableSelection>| {
            handle_selection_change(ctx, sel, &bs)
        })
        .on_context_menu(move |ev: &DataTableContextMenu| handle_context_menu(ctx, ev, &bm))
        .on_visible_rows_change(move |range: &DataTableRange| {
            handle_visible_rows_change(ctx, range)
        })
        .on_column_move(move |mv: &DataTableColumnMove| handle_column_move(ctx, &move_c, mv))
        .on_column_resize(move |ev: &DataTableEvent| handle_column_resize(ctx, &resize_c, ev))
}

fn hover_tip_overlay(hover: CellHover) -> impl IntoElement {
    when(
        move || hover.text.get().is_some(),
        move || {
            overlay()
                .pointer_events(PointerEvents::None)
                .anchor_point(hover.at)
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(px(6.0))
                .margin(px(8.0))
                .child(cell_tip(move || hover.text.get().unwrap_or_default()))
        },
    )
}

fn initial_follow_state(
    selected: Signal<Option<u64>>,
    rows: Signal<Vec<Arc<RowLine>>>,
    sort: Signal<Option<ListSort>>,
) -> bool {
    let Some(id) = selected.get_untracked() else {
        return true;
    };
    let sort = sort.get_untracked();
    rows.with_untracked(|r| find_row_index(r, id, sort).is_none_or(|i| i + 1 >= r.len()))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flow_table(
    rows: Signal<Vec<Arc<RowLine>>>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    compose: Compose,
    columns: Signal<ListColumns>,
    sort: Signal<Option<ListSort>>,
    controls: Arc<Controls>,
    empty_state: EmptyFilterState,
    table_layout: FlowTableLayout,
    picked: Signal<Option<u64>>,
    menu_open: Signal<bool>,
    header_menu: Signal<bool>,
    menu_at: Signal<Point<Points>>,
) -> impl IntoElement {
    let table = component_ref::<DataTable>();
    let blur_table = make_table_blur(table);
    let saved_cols = saved_config();
    let ctx = TableCtx {
        rows,
        selected,
        baseline,
        compose,
        columns,
        sort,
        filter: empty_state.effective_filter,
        table_layout,
        widths: signal(saved_cols.column_widths),
        widths_tb: signal(saved_cols.column_widths_top_bottom),
        picked,
        menu_open,
        header_menu,
        menu_at,
        hover: CellHover {
            text: signal(None),
            at: signal(Default::default()),
            intent: stored(None),
        },
        follow: stored(initial_follow_state(selected, rows, sort)),
        followed_count: stored(0_u32),
        save_job: stored(None),
        table,
    };
    bind_table_effects(ctx);

    // The hover bubble stays beside the table. A tooltip inside a cell is
    // disposed when DataTable recycles that cell, and the binding then
    // reads a prop whose owner is gone.
    // Remount only on explicit `order_rev` changes (up/down buttons or reset);
    // visibility toggles update `DataTableColumn.hidden` reactively in place.
    let order_rev = computed(move || columns.with(|c| c.order_rev));
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(dynamic(move || {
            let _ = order_rev.get();
            Some(mount_data_table(
                ctx,
                Rc::clone(&blur_table),
                controls.clone(),
                empty_state.clone(),
            ))
        }))
        .child(hover_tip_overlay(ctx.hover))
}

#[derive(Clone, Copy)]
pub(crate) struct CellHover {
    pub(crate) text: Signal<Option<String>>,
    pub(crate) at: Signal<Point<Points>>,
    pub(crate) intent: Stored<Option<Spawned<()>>>,
}

pub(crate) fn hide_cell_hover(hover: CellHover) {
    hover.intent.replace(None);
    if hover.text.with_untracked(Option::is_some) {
        hover.text.set(None);
    }
}

pub(crate) fn show_cell_hover(hover: CellHover, event: &MouseEvent, text: String) {
    if text.is_empty() {
        hide_cell_hover(hover);
        return;
    }
    hover.at.set(event.page_position);
    if hover
        .text
        .with_untracked(|cur| cur.as_deref() == Some(text.as_str()))
    {
        hover.intent.replace(None);
        return;
    }
    if hover.text.with_untracked(Option::is_some) {
        hover.intent.replace(None);
        hover.text.set(Some(text));
    } else {
        hover
            .intent
            .replace(Some(set_timeout(Duration::from_millis(280), move || {
                hover.text.set(Some(text));
            })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_with_id(id: u64) -> Arc<RowLine> {
        Arc::new(super::super::tests_v05::make_row(
            id,
            "api.vicanso.dev",
            &format!("/{id}"),
        ))
    }

    #[test]
    fn find_row_index_handles_none_id_asc_desc_and_custom_sort() {
        let asc = vec![
            row_with_id(1),
            row_with_id(4),
            row_with_id(9),
            row_with_id(15),
        ];
        assert_eq!(find_row_index(&asc, 1, None), Some(0));
        assert_eq!(find_row_index(&asc, 9, None), Some(2));
        assert_eq!(find_row_index(&asc, 7, None), None);

        let id_asc = Some(ListSort {
            column: ListColumn::Id,
            desc: false,
        });
        assert_eq!(find_row_index(&asc, 15, id_asc), Some(3));

        let desc = vec![
            row_with_id(15),
            row_with_id(9),
            row_with_id(4),
            row_with_id(1),
        ];
        let id_desc = Some(ListSort {
            column: ListColumn::Id,
            desc: true,
        });
        assert_eq!(find_row_index(&desc, 15, id_desc), Some(0));
        assert_eq!(find_row_index(&desc, 4, id_desc), Some(2));
        assert_eq!(find_row_index(&desc, 10, id_desc), None);

        let custom_order = vec![
            row_with_id(9),
            row_with_id(1),
            row_with_id(15),
            row_with_id(4),
        ];
        let by_method = Some(ListSort {
            column: ListColumn::Method,
            desc: false,
        });
        assert_eq!(find_row_index(&custom_order, 1, by_method), Some(1));
        assert_eq!(find_row_index(&custom_order, 4, by_method), Some(3));
        assert_eq!(find_row_index(&custom_order, 99, by_method), None);
    }
}
