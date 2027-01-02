#[allow(unused_imports)]
use super::*;

#[derive(Clone, PartialEq)]
pub(crate) struct RowLine {
    pub(crate) id: u64,
    pub(crate) id_str: SharedString,
    pub(crate) method: SharedString,
    pub(crate) status: Option<u16>,
    pub(crate) grpc_status: Option<i32>,
    pub(crate) grpc_message: Option<String>,
    pub(crate) time: SharedString,
    pub(crate) gap_nanos: u128,
    /// Local `HH:MM:SS.mmm`, populated lazily on hover unless explicitly provided.
    pub(crate) clock: SharedString,
    pub(crate) clock_at: Option<SystemTime>,
    /// Request start until the full response. `—` while it is still open.
    pub(crate) elapsed: SharedString,
    pub(crate) elapsed_nanos: Option<u128>,
    pub(crate) elapsed_slow: bool,
    pub(crate) host: SharedString,
    pub(crate) client_ip: SharedString,
    pub(crate) path: SharedString,
    pub(crate) host_path: SharedString,
    pub(crate) url: SharedString,
    pub(crate) comment: String,
    pub(crate) protocol: SharedString,
    pub(crate) size: SharedString,
    pub(crate) size_bytes: u64,
    pub(crate) failed: bool,
    pub(crate) tunnel_passthrough: bool,
    pub(crate) tunnel_open: bool,
    pub(crate) pinned: bool,
    pub(crate) color: Option<session::FlowColor>,
    pub(crate) is_marker: bool,
    /// Compact rule category icons (e.g. `✎`, `↪`, `⏸`, `⛔`, `⏱`) when rules matched.
    pub(crate) rule_marker: String,
    /// Attributed rule hit summary shown in the path cell hover bubble.
    pub(crate) rule_summary: String,
    /// First 8 hex characters of the share that pushed this row. Empty for local capture.
    pub(crate) relay_short: String,
}

impl RowLine {
    pub(crate) fn clock_label(&self) -> String {
        if !self.clock.is_empty() {
            self.clock.to_string()
        } else if let Some(at) = self.clock_at {
            present::format_clock(at)
        } else {
            String::new()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ListSort {
    pub(crate) column: ListColumn,
    pub(crate) desc: bool,
}

impl ListSort {
    pub(crate) fn toggle(current: Option<Self>, column: ListColumn) -> Option<Self> {
        match current {
            Some(Self {
                column: cur,
                desc: false,
            }) if cur == column => Some(Self { column, desc: true }),
            Some(Self {
                column: cur,
                desc: true,
            }) if cur == column => None,
            _ => Some(Self {
                column,
                desc: false,
            }),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ListColumns {
    pub(crate) id: bool,
    pub(crate) method: bool,
    pub(crate) path: bool,
    pub(crate) status: bool,
    pub(crate) gap: bool,
    pub(crate) elapsed: bool,
    pub(crate) size: bool,
    pub(crate) protocol: bool,
    pub(crate) host: bool,
    pub(crate) client_ip: bool,
    pub(crate) path_display: config::PathDisplay,
    pub(crate) ellipsize: config::ListEllipsize,
    pub(crate) order: [ListColumn; 10],
    pub(crate) order_rev: u64,
}

impl PartialEq for ListColumns {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.method == other.method
            && self.path == other.path
            && self.status == other.status
            && self.gap == other.gap
            && self.elapsed == other.elapsed
            && self.size == other.size
            && self.protocol == other.protocol
            && self.host == other.host
            && self.client_ip == other.client_ip
            && self.path_display == other.path_display
            && self.ellipsize == other.ellipsize
            && self.order == other.order
    }
}

impl Eq for ListColumns {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListColumn {
    Id,
    Method,
    Path,
    Status,
    Gap,
    Elapsed,
    Size,
    Protocol,
    Host,
    ClientIp,
}

type ColMeta = (ListColumn, &'static str, &'static str, &'static str, bool);

const COLUMNS_META: [ColMeta; 10] = [
    (ListColumn::Id, "id", "序号", "#", true),
    (ListColumn::Method, "method", "方法", "Method", true),
    (ListColumn::Path, "path", "路径", "Path", true),
    (ListColumn::Status, "status", "状态", "Status", false),
    (ListColumn::Gap, "gap", "间隔", "Gap", false),
    (ListColumn::Elapsed, "elapsed", "耗时", "Elapsed", false),
    (ListColumn::Size, "size", "大小", "Size", false),
    (ListColumn::Protocol, "protocol", "协议", "Protocol", false),
    (ListColumn::Host, "host", "主机", "Host", false),
    (
        ListColumn::ClientIp,
        "client_ip",
        "来源 IP",
        "Client IP",
        false,
    ),
];

fn col_meta(col: ListColumn) -> &'static ColMeta {
    COLUMNS_META
        .iter()
        .find(|meta| meta.0 == col)
        .expect("known column")
}

impl ListColumn {
    pub(crate) const ORDERED: [Self; 10] = [
        Self::Id,
        Self::Method,
        Self::Path,
        Self::Status,
        Self::Gap,
        Self::Elapsed,
        Self::Size,
        Self::Protocol,
        Self::Host,
        Self::ClientIp,
    ];

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        COLUMNS_META.iter().find(|m| m.1 == key).map(|m| m.0)
    }

    pub(crate) fn is_fixed(self) -> bool {
        col_meta(self).4
    }

    pub(crate) fn order_from_keys(keys: &[String]) -> [Self; 10] {
        let resolved = config::resolve_column_order(keys);
        let mut out = Self::ORDERED;
        for (slot, key) in out.iter_mut().zip(resolved.iter()) {
            if let Some(col) = Self::from_key(key) {
                *slot = col;
            }
        }
        out
    }

    pub(crate) fn key(self) -> &'static str {
        col_meta(self).1
    }

    pub(crate) fn labels(self) -> (&'static str, &'static str) {
        let m = col_meta(self);
        (m.2, m.3)
    }
}

impl ListColumns {
    pub(crate) fn from_config(config: &config::Config) -> Self {
        Self {
            id: config.show_id,
            method: config.show_method,
            path: config.show_path,
            status: config.show_status,
            gap: config.show_gap,
            elapsed: config.show_elapsed,
            size: config.show_size,
            protocol: config.show_protocol,
            host: config.show_host,
            client_ip: config.show_client_ip,
            path_display: config.path_display,
            ellipsize: config.ellipsize,
            order: ListColumn::order_from_keys(&config.column_order),
            order_rev: 0,
        }
    }

    fn flag_mut(&mut self, column: ListColumn) -> &mut bool {
        match column {
            ListColumn::Id => &mut self.id,
            ListColumn::Method => &mut self.method,
            ListColumn::Path => &mut self.path,
            ListColumn::Status => &mut self.status,
            ListColumn::Gap => &mut self.gap,
            ListColumn::Elapsed => &mut self.elapsed,
            ListColumn::Size => &mut self.size,
            ListColumn::Protocol => &mut self.protocol,
            ListColumn::Host => &mut self.host,
            ListColumn::ClientIp => &mut self.client_ip,
        }
    }

    pub(crate) fn on(mut self, column: ListColumn) -> bool {
        *self.flag_mut(column)
    }

    pub(crate) fn first_visible(self) -> Option<ListColumn> {
        self.order.into_iter().find(|&col| self.on(col))
    }

    pub(crate) fn last_visible(self) -> Option<ListColumn> {
        self.order.into_iter().rev().find(|&col| self.on(col))
    }

    pub(crate) fn visible_count(self) -> usize {
        self.order.into_iter().filter(|&col| self.on(col)).count()
    }

    pub(crate) fn toggle(self, column: ListColumn) -> Self {
        let mut next = self;
        let flag = next.flag_mut(column);
        *flag = !*flag;
        if next.visible_count() == 0 {
            return self;
        }
        next
    }

    pub(crate) fn can_move_slot(slot: usize, delta: isize) -> bool {
        let Some(target) = slot
            .checked_add_signed(delta)
            .filter(|&t| t < ListColumn::ORDERED.len())
        else {
            return false;
        };
        (slot < 3) == (target < 3)
    }

    #[cfg(test)]
    pub(crate) fn can_move(self, column: ListColumn, delta: isize) -> bool {
        let Some(slot) = self.order.iter().position(|&col| col == column) else {
            return false;
        };
        Self::can_move_slot(slot, delta)
    }

    pub(crate) fn move_by(mut self, column: ListColumn, delta: isize) -> Self {
        let Some(slot) = self.order.iter().position(|&col| col == column) else {
            return self;
        };
        if !Self::can_move_slot(slot, delta) {
            return self;
        }
        let target = (slot as isize + delta) as usize;
        self.order.swap(slot, target);
        self.order_rev = self.order_rev.wrapping_add(1);
        self
    }

    pub(crate) fn apply_visible_order(mut self, visible_keys: &[SharedString]) -> Self {
        let before = self;
        for fixed_zone in [true, false] {
            let picked: Vec<ListColumn> = visible_keys
                .iter()
                .filter_map(|key| ListColumn::from_key(key.as_ref()))
                .filter(|&col| col.is_fixed() == fixed_zone && before.on(col))
                .collect();
            let current: Vec<ListColumn> = self
                .order
                .into_iter()
                .filter(|&col| col.is_fixed() == fixed_zone && before.on(col))
                .collect();
            if picked.len() != current.len() || !current.iter().all(|col| picked.contains(col)) {
                continue;
            }
            let mut iter = picked.into_iter();
            for slot in &mut self.order {
                if slot.is_fixed() == fixed_zone
                    && before.on(*slot)
                    && let Some(col) = iter.next()
                {
                    *slot = col;
                }
            }
        }
        self
    }

    pub(crate) fn has_custom_order(self) -> bool {
        self.order != ListColumn::ORDERED
    }

    pub(crate) fn reset_order(mut self) -> Self {
        if self.order == ListColumn::ORDERED {
            return self;
        }
        self.order = ListColumn::ORDERED;
        self.order_rev = self.order_rev.wrapping_add(1);
        self
    }

    pub(crate) fn with_path_display(self, path_display: config::PathDisplay) -> Self {
        Self {
            path_display,
            ..self
        }
    }

    pub(crate) fn with_ellipsize(self, ellipsize: config::ListEllipsize) -> Self {
        Self { ellipsize, ..self }
    }

    pub(crate) fn ellipsize_mode(self) -> EllipsizeMode {
        match self.ellipsize {
            config::ListEllipsize::Head => EllipsizeMode::Head,
            config::ListEllipsize::Middle => EllipsizeMode::Middle,
            config::ListEllipsize::Tail => EllipsizeMode::Tail,
        }
    }

    pub(crate) fn order_keys(self) -> Vec<String> {
        let keys: Vec<String> = self
            .order
            .into_iter()
            .map(|col| col.key().to_string())
            .collect();
        config::normalize_column_order(&keys)
    }

    pub(crate) fn write(self, config: &mut config::Config) {
        config.show_id = self.id;
        config.show_method = self.method;
        config.show_path = self.path;
        config.show_status = self.status;
        config.show_gap = self.gap;
        config.show_elapsed = self.elapsed;
        config.show_size = self.size;
        config.show_protocol = self.protocol;
        config.show_host = self.host;
        config.show_client_ip = self.client_ip;
        config.path_display = self.path_display;
        config.show_full_url = self.path_display == config::PathDisplay::FullUrl;
        config.ellipsize = self.ellipsize;
        config.column_order = self.order_keys();
    }
}

/// Columns the table shows, in order. Id, Method, and Path (when shown) stay in
/// the fixed left group. The rest scroll under them.
/// Widths are the last saved drag, not a live value: the table keeps a drag
/// until this list changes, and a changed width here would fight the drag.
#[cfg(test)]
pub(crate) fn flow_table_columns(
    shown: ListColumns,
    widths: &HashMap<String, u32>,
) -> Vec<DataTableColumn> {
    flow_table_columns_for_layout(shown, widths, false, 0.0)
}

/// Columns whose content is compact/numeric/badge metrics that scale linearly when zoomed.
pub(crate) fn is_zoom_scaled_column(col: ListColumn) -> bool {
    !matches!(col, ListColumn::Path | ListColumn::Host)
}

fn normalize_metric_scale(text_scale: f32) -> f32 {
    if text_scale.is_finite() {
        text_scale.clamp(1.0, 1.6)
    } else {
        1.0
    }
}

fn col_limit_max(col: ListColumn, metric_scale: f32) -> u32 {
    let raw = config::column_width_limit(col.key())
        .expect("known column")
        .max;
    if is_zoom_scaled_column(col) && metric_scale > 1.0 {
        (raw as f32 * metric_scale).round() as u32
    } else {
        raw
    }
}

fn scale_metric_width(col: ListColumn, base: u32, metric_scale: f32) -> u32 {
    let limit = config::column_width_limit(col.key()).expect("known column");
    if !is_zoom_scaled_column(col) || metric_scale <= 1.0 {
        return base;
    }
    let scaled_max = col_limit_max(col, metric_scale);
    ((base as f32 * metric_scale).round() as u32).clamp(limit.min, scaled_max)
}

fn flex_column_floor(col: ListColumn, min_floor: u32) -> u32 {
    config::column_width_limit(col.key())
        .expect("known column")
        .min
        .max(min_floor)
}

fn shrink_flex_columns(
    visible: &[ListColumn],
    resolved: &mut [u32],
    widths: &HashMap<String, u32>,
    floor_min: u32,
    mut excess: u32,
) {
    for (idx, col) in visible.iter().enumerate() {
        if excess == 0 {
            break;
        }
        if !matches!(col, ListColumn::Path | ListColumn::Host) || widths.contains_key(col.key()) {
            continue;
        }
        let min_w = flex_column_floor(*col, floor_min);
        let cut = resolved[idx].saturating_sub(min_w).min(excess);
        resolved[idx] -= cut;
        excess -= cut;
    }
}

fn shrink_split_core_columns(
    visible: &[ListColumn],
    resolved: &mut [u32],
    widths: &HashMap<String, u32>,
    available_w: f32,
) {
    let Some(status_idx) = visible.iter().position(|col| *col == ListColumn::Status) else {
        return;
    };
    let core_total: u32 = resolved[..=status_idx].iter().sum();
    let target = (available_w - 8.0).max(0.0) as u32;
    if core_total > target {
        shrink_flex_columns(
            &visible[..=status_idx],
            &mut resolved[..=status_idx],
            widths,
            0,
            core_total - target,
        );
    }

    // Phase 2: if Elapsed is visible after Status, trim unset Path/Host columns down to a
    // soft floor in an all-or-nothing pass so Elapsed avoids mid-character clipping at 1200x760.
    let Some(elapsed_idx) = visible.iter().position(|col| *col == ListColumn::Elapsed) else {
        return;
    };
    if elapsed_idx <= status_idx {
        return;
    }
    let elapsed_total: u32 = resolved[..=elapsed_idx].iter().sum();
    if elapsed_total <= target {
        return;
    }
    const SPLIT_SOFT_FLEX_MIN: u32 = 220;
    let excess = elapsed_total - target;
    let avail: u32 = visible[..=elapsed_idx]
        .iter()
        .enumerate()
        .filter(|(_, col)| matches!(col, ListColumn::Path | ListColumn::Host))
        .filter(|(_, col)| !widths.contains_key(col.key()))
        .map(|(idx, col)| {
            resolved[idx].saturating_sub(flex_column_floor(*col, SPLIT_SOFT_FLEX_MIN))
        })
        .sum();
    if avail >= excess {
        shrink_flex_columns(
            &visible[..=elapsed_idx],
            &mut resolved[..=elapsed_idx],
            widths,
            SPLIT_SOFT_FLEX_MIN,
            excess,
        );
    }
}

fn expand_top_bottom_columns(
    visible: &[ListColumn],
    resolved: &mut [u32],
    widths: &HashMap<String, u32>,
    available_w: f32,
    metric_scale: f32,
) {
    let total: u32 = resolved.iter().sum();
    let target = (available_w - 16.0).max(0.0) as u32;
    if target <= total {
        return;
    }
    let mut extra = target - total;
    // First give ~75% of spare width to unset flexible text columns (`path`, `host`).
    let flex_share = (extra * 3) / 4;
    let mut flex_used = 0_u32;
    for (idx, col) in visible.iter().enumerate() {
        if !matches!(col, ListColumn::Path | ListColumn::Host) || widths.contains_key(col.key()) {
            continue;
        }
        let room = col_limit_max(*col, metric_scale).saturating_sub(resolved[idx]);
        let add = (flex_share.saturating_sub(flex_used)).min(room);
        resolved[idx] += add;
        flex_used += add;
    }
    extra = extra.saturating_sub(flex_used);
    // Distribute remaining extra evenly across all unset columns, then pass any leftover to `path`/`host`.
    let unset_indices: Vec<usize> = visible
        .iter()
        .enumerate()
        .filter(|(_, col)| !widths.contains_key(col.key()))
        .map(|(i, _)| i)
        .collect();
    if extra == 0 || unset_indices.is_empty() {
        return;
    }
    let per = (extra / unset_indices.len() as u32).max(1);
    for cap in [per, u32::MAX] {
        for &idx in &unset_indices {
            if extra == 0 {
                break;
            }
            let room = col_limit_max(visible[idx], metric_scale).saturating_sub(resolved[idx]);
            let add = cap.min(room).min(extra);
            resolved[idx] += add;
            extra -= add;
        }
    }
}

fn build_data_table_column(
    col: ListColumn,
    width: u32,
    hidden: bool,
    metric_scale: f32,
) -> DataTableColumn {
    let key = col.key();
    let limit = config::column_width_limit(key).expect("known column");
    let mut column = DataTableColumn::default();
    column.key = key.into();
    column.width = Some(px(width as f32));
    column.min_width = Some(px(limit.min as f32));
    column.max_width = Some(px(col_limit_max(col, metric_scale) as f32));
    column.fixed = ColumnFixed::from(col.is_fixed());
    column.resizable = Some(true);
    column.movable = Some(true);
    column.selectable = Some(false);
    column.hidden = hidden;
    column
}

#[cfg(test)]
pub(crate) fn flow_table_columns_for_layout(
    shown: ListColumns,
    widths: &HashMap<String, u32>,
    top_bottom: bool,
    available_w: f32,
) -> Vec<DataTableColumn> {
    flow_table_columns_for_layout_scaled(shown, widths, top_bottom, available_w, 1.0)
}

/// Resolves flow-table columns with compact/numeric column widths scaled by `text_scale` (`>= 1.0`)
/// so magnified table typography (`scaled_px(12.0)`) never collides with neighboring cells.
pub(crate) fn flow_table_columns_for_layout_scaled(
    shown: ListColumns,
    widths: &HashMap<String, u32>,
    top_bottom: bool,
    available_w: f32,
    text_scale: f32,
) -> Vec<DataTableColumn> {
    let metric_scale = normalize_metric_scale(text_scale);
    let default_width = |col: ListColumn| -> u32 {
        let key = col.key();
        let limit = config::column_width_limit(key).expect("known column");
        let base = widths.get(key).copied().unwrap_or(limit.default);
        scale_metric_width(col, base, metric_scale)
    };
    let visible: Vec<ListColumn> = shown
        .order
        .into_iter()
        .filter(|&col| shown.on(col))
        .collect();
    let mut resolved: Vec<u32> = visible.iter().copied().map(default_width).collect();
    if available_w.is_finite() && available_w > 0.0 {
        if top_bottom {
            expand_top_bottom_columns(&visible, &mut resolved, widths, available_w, metric_scale);
        } else {
            shrink_split_core_columns(&visible, &mut resolved, widths, available_w);
        }
    }
    let mut vis_iter = resolved.into_iter();
    shown
        .order
        .into_iter()
        .map(|col| {
            if shown.on(col) {
                let width = vis_iter.next().expect("visible width present");
                build_data_table_column(col, width, false, metric_scale)
            } else {
                build_data_table_column(col, default_width(col), true, metric_scale)
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EffectivePathDisplay {
    PathOnly,
    HostAndPath,
    FullUrl,
}

pub(crate) fn filter_has_host(filter: &str) -> bool {
    let normalized = crate::session::normalize_filter_pipes(filter);
    normalized.split_whitespace().any(|token| {
        let lower = token.to_ascii_lowercase();
        let val = lower
            .strip_prefix("host:")
            .or_else(|| lower.strip_prefix("domain:"));
        val.is_some_and(|v| v.split(['|', ',']).any(|part| !part.trim().is_empty()))
    })
}

pub(crate) fn effective_path_display(
    columns: ListColumns,
    effective_filter: &str,
) -> EffectivePathDisplay {
    match columns.path_display {
        config::PathDisplay::Auto => {
            if columns.host || filter_has_host(effective_filter) {
                EffectivePathDisplay::PathOnly
            } else {
                EffectivePathDisplay::HostAndPath
            }
        }
        config::PathDisplay::PathOnly => EffectivePathDisplay::PathOnly,
        config::PathDisplay::HostAndPath => EffectivePathDisplay::HostAndPath,
        config::PathDisplay::FullUrl => EffectivePathDisplay::FullUrl,
    }
}

pub(crate) fn effective_path_hover_display(
    columns: ListColumns,
    effective_filter: &str,
) -> EffectivePathDisplay {
    let display = effective_path_display(columns, effective_filter);
    if columns.path_display == config::PathDisplay::Auto
        && display == EffectivePathDisplay::PathOnly
        && !columns.host
    {
        EffectivePathDisplay::FullUrl
    } else {
        display
    }
}

/// Column titles follow the same `tr` pair as the rest of the window.
/// Called while the `.columns` prop runs, so a language change rebuilds them.
pub(crate) fn flow_column_title(key: &str, display: EffectivePathDisplay) -> String {
    if key == "path" && display == EffectivePathDisplay::FullUrl {
        return "URL".to_string();
    }
    ListColumn::from_key(key)
        .map(|col| {
            let (zh, en) = col.labels();
            tr(zh, en)()
        })
        .unwrap_or_default()
}

pub(crate) fn flow_table_classes() -> DataTableClasses {
    flow_table_theme_classes()
}
