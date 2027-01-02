//! Read-only imported session tabs (.har / .chlsj) and cross-tab baseline diff (E10 / ADR-22).

#[allow(unused_imports)]
use super::*;

pub(crate) const LIVE_TAB_ID: u64 = 0;
pub(crate) const MAX_IMPORTED_TABS: usize = 8;

/// Lightweight reactive summary of a session tab for the tab bar UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TabSummary {
    pub(crate) id: u64,
    pub(crate) name: String,
    pub(crate) count: usize,
    pub(crate) read_only: bool,
    pub(crate) has_source_har: bool,
}

/// Cross-tab baseline reference storing the owning tab id, flow id, and hydrated snapshot.
#[derive(Clone, Debug)]
pub(crate) struct BaselineRef {
    pub(crate) tab_id: u64,
    pub(crate) flow_id: u64,
    pub(crate) snapshot: session::Flow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TabLimitError;

struct ImportedSessionTab {
    id: u64,
    name: String,
    session: session::Session,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    source_path: Option<std::path::PathBuf>,
}

/// Manages the Live tab alongside up to `MAX_IMPORTED_TABS` read-only imported sessions.
pub(crate) struct SessionTabsStore {
    active_tab: u64,
    next_tab_id: u64,
    tabs: Vec<ImportedSessionTab>,
    baseline: Option<BaselineRef>,
    version: u64,
}

impl Default for SessionTabsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionTabsStore {
    pub(crate) fn new() -> Self {
        Self {
            active_tab: LIVE_TAB_ID,
            next_tab_id: 1,
            tabs: Vec::new(),
            baseline: None,
            version: 0,
        }
    }

    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    pub(crate) fn active_tab_id(&self) -> u64 {
        self.active_tab
    }

    pub(crate) fn is_active_read_only(&self) -> bool {
        self.active_tab != LIVE_TAB_ID
    }

    #[cfg(test)]
    pub(crate) fn imported_count(&self) -> usize {
        self.tabs.len()
    }

    #[cfg(test)]
    pub(crate) fn open_session(
        &mut self,
        name: String,
        session: session::Session,
    ) -> Result<u64, TabLimitError> {
        self.open_session_with_source(name, session, None)
    }

    pub(crate) fn open_session_with_source(
        &mut self,
        name: String,
        session: session::Session,
        source_path: Option<std::path::PathBuf>,
    ) -> Result<u64, TabLimitError> {
        if self.tabs.len() >= MAX_IMPORTED_TABS {
            return Err(TabLimitError);
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let clean_name = if name.trim().is_empty() {
            format!("import-{id}.har")
        } else {
            name.trim().to_string()
        };
        self.tabs.push(ImportedSessionTab {
            id,
            name: clean_name,
            session,
            source_path,
        });
        self.active_tab = id;
        self.version = self.version.wrapping_add(1);
        Ok(id)
    }

    pub(crate) fn switch_to(&mut self, tab_id: u64) -> bool {
        if tab_id != LIVE_TAB_ID && !self.tabs.iter().any(|tab| tab.id == tab_id) {
            return false;
        }
        if self.active_tab != tab_id {
            self.active_tab = tab_id;
            self.version = self.version.wrapping_add(1);
        }
        true
    }

    pub(crate) fn close_tab(&mut self, tab_id: u64) -> bool {
        if tab_id == LIVE_TAB_ID {
            return false;
        }
        let Some(pos) = self.tabs.iter().position(|tab| tab.id == tab_id) else {
            return false;
        };
        self.tabs.remove(pos);
        if self.active_tab == tab_id {
            self.active_tab = if pos > 0 {
                self.tabs[pos - 1].id
            } else {
                LIVE_TAB_ID
            };
        }
        if self.baseline.as_ref().is_some_and(|b| b.tab_id == tab_id) {
            self.baseline = None;
        }
        self.version = self.version.wrapping_add(1);
        true
    }

    pub(crate) fn summaries(&self, live_count: usize) -> Vec<TabSummary> {
        let mut out = Vec::with_capacity(self.tabs.len() + 1);
        out.push(TabSummary {
            id: LIVE_TAB_ID,
            name: String::new(),
            count: live_count,
            read_only: false,
            has_source_har: false,
        });
        for tab in &self.tabs {
            out.push(TabSummary {
                id: tab.id,
                name: tab.name.clone(),
                count: tab.session.len(),
                read_only: true,
                has_source_har: tab.source_path.is_some(),
            });
        }
        out
    }

    pub(crate) fn active_session(&self) -> Option<&session::Session> {
        if self.active_tab == LIVE_TAB_ID {
            None
        } else {
            self.tabs
                .iter()
                .find(|tab| tab.id == self.active_tab)
                .map(|tab| &tab.session)
        }
    }

    pub(crate) fn set_baseline_ref(&mut self, tab_id: u64, flow: session::Flow) {
        self.baseline = Some(BaselineRef {
            tab_id,
            flow_id: flow.id,
            snapshot: flow,
        });
        self.version = self.version.wrapping_add(1);
    }

    pub(crate) fn clear_baseline(&mut self) {
        if self.baseline.take().is_some() {
            self.version = self.version.wrapping_add(1);
        }
    }

    pub(crate) fn clear_baseline_for_tab(&mut self, tab_id: u64) {
        if self.baseline.as_ref().is_some_and(|b| b.tab_id == tab_id) {
            self.baseline = None;
            self.version = self.version.wrapping_add(1);
        }
    }

    pub(crate) fn baseline_ref(&self) -> Option<&BaselineRef> {
        self.baseline.as_ref()
    }

    pub(crate) fn baseline_id_for_tab(&self, tab_id: u64) -> Option<u64> {
        self.baseline
            .as_ref()
            .filter(|b| b.tab_id == tab_id)
            .map(|b| b.flow_id)
    }

    pub(crate) fn baseline_key(&self) -> Option<(u64, u64)> {
        self.baseline.as_ref().map(|b| (b.tab_id, b.flow_id))
    }
}

pub(crate) fn tab_display_name(path: &str) -> String {
    let trimmed = path.trim();
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if trimmed.is_empty() {
                "import.har".to_string()
            } else {
                trimmed.to_string()
            }
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn build_imported_session(
    items: Vec<crate::har::Imported>,
) -> (session::Session, usize) {
    let mut session = session::Session::default();
    let count = session.import_flows(items);
    (session, count)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn active_all_hydrated_flows(controls: &Controls) -> Vec<session::Flow> {
    let plans = with_active_session(controls, |session| {
        session
            .iter()
            .filter_map(|flow| session.deferred_hydration(flow.id))
            .collect::<Vec<_>>()
    });
    plans
        .into_iter()
        .map(session::DeferredFlowHydration::hydrate)
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn save_session_filename(controls: &Controls, unix_secs: u64) -> String {
    let active_ro_name = lock_with(&controls.session_tabs, |store| {
        let active = store.active_tab_id();
        (active != LIVE_TAB_ID)
            .then(|| {
                store
                    .tabs
                    .iter()
                    .find(|t| t.id == active)
                    .map(|t| t.name.clone())
            })
            .flatten()
    });
    match active_ro_name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.to_ascii_lowercase().ends_with(".har") {
                trimmed.to_string()
            } else {
                let stem = std::path::Path::new(trimmed)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("zniff-session");
                format!("{stem}.har")
            }
        }
        None => format!("zniff-session-{unix_secs}.har"),
    }
}

/// Restores every flow in imported tab `tab_id` (preserving pins, comments, markers, colors,
/// rules, trailers, conn info, and WS messages) into the Live session and switches back to Live.
pub(crate) fn restore_tab_flows_to_live(
    controls: &Controls,
    tab_id: u64,
) -> Option<(usize, String)> {
    if tab_id == LIVE_TAB_ID {
        return None;
    }
    let (name, flows) = lock_with(&controls.session_tabs, |store| {
        let tab = store.tabs.iter().find(|t| t.id == tab_id)?;
        let flows = tab
            .session
            .iter()
            .filter_map(|flow| tab.session.deferred_hydration(flow.id))
            .map(session::DeferredFlowHydration::hydrate)
            .collect::<Vec<_>>();
        Some((tab.name.clone(), flows))
    })?;
    if flows.is_empty() {
        return Some((0, name));
    }
    let count = controls.hub.restore_flows(flows);
    lock_with(&controls.session_tabs, |store| {
        let _ = store.switch_to(LIVE_TAB_ID);
    });
    set_status(
        controls,
        StatusMsg::SessionRestored {
            count,
            name: name.clone(),
        },
    );
    Some((count, name))
}

fn lock_tabs(controls: &Controls) -> std::sync::MutexGuard<'_, SessionTabsStore> {
    controls
        .session_tabs
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_imported_flows_tab(
    controls: &Controls,
    path: &str,
    items: Vec<crate::har::Imported>,
) {
    open_imported_tab_inner(controls, path, None, items);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_imported_har_tab(
    controls: &Controls,
    path: &std::path::Path,
    items: Vec<crate::har::Imported>,
) {
    let display = path.display().to_string();
    open_imported_tab_inner(controls, &display, Some(path.to_path_buf()), items);
}

#[cfg(not(target_arch = "wasm32"))]
fn open_imported_tab_inner(
    controls: &Controls,
    display_path: &str,
    source_path: Option<std::path::PathBuf>,
    items: Vec<crate::har::Imported>,
) {
    let (session, count) = build_imported_session(items);
    let result = lock_tabs(controls).open_session_with_source(
        tab_display_name(display_path),
        session,
        source_path,
    );
    match result {
        Ok(_) => set_status(
            controls,
            StatusMsg::Imported {
                count,
                path: display_path.to_string(),
            },
        ),
        Err(TabLimitError) => set_status(controls, StatusMsg::TabLimitReached(MAX_IMPORTED_TABS)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn replay_har_pattern_for_session(session: &session::Session) -> String {
    let mut hosts: Vec<String> = Vec::new();
    for flow in session.iter() {
        if flow.is_marker() {
            continue;
        }
        let host = flow.host.trim();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            continue;
        }
        let lower = host.to_ascii_lowercase();
        if !hosts.contains(&lower) {
            hosts.push(lower);
            if hosts.len() > 4 {
                return "*".to_string();
            }
        }
    }
    if hosts.is_empty() {
        "*".to_string()
    } else {
        hosts.join("|")
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn enable_replay_har_for_tab(
    controls: &Controls,
    tab_id: u64,
    profiles: Option<ProfileSignals>,
) -> Option<String> {
    if tab_id == LIVE_TAB_ID {
        return None;
    }
    let (source_path, pattern) = lock_with(&controls.session_tabs, |store| {
        let tab = store.tabs.iter().find(|t| t.id == tab_id)?;
        let path = tab.source_path.as_ref()?.clone();
        Some((path, replay_har_pattern_for_session(&tab.session)))
    })?;
    let path_str = source_path.display().to_string();
    let existing = profiles
        .map(|p| p.rules.get_untracked())
        .unwrap_or_else(|| controls.hub.rules_text());
    let next = crate::rules::append_replay_har_line(&existing, &pattern, &path_str, true)?;
    if let Some(p) = profiles {
        p.rules.set(next.clone());
        p.rules_on.set(true);
    }
    controls.hub.set_rules(&next);
    controls.hub.set_rules_enabled(true);
    ui_save_pref(controls, PrefName::Rules, |cfg| {
        cfg.rules = next;
        cfg.rules_enabled = true;
    });
    set_status(
        controls,
        StatusMsg::ReplayHarEnabled {
            pattern,
            path: path_str.clone(),
        },
    );
    Some(path_str)
}

pub(crate) fn with_active_session<R>(
    controls: &Controls,
    f: impl FnOnce(&session::Session) -> R,
) -> R {
    let guard = lock_tabs(controls);
    if let Some(session) = guard.active_session() {
        return f(session);
    }
    drop(guard);
    controls.hub.with_session(|s| f(s))
}

pub(crate) fn hydrated_active_flow(controls: &Controls, id: u64) -> Option<session::Flow> {
    with_active_session(controls, |session| session.deferred_hydration(id))
        .map(session::DeferredFlowHydration::hydrate)
}

pub(crate) fn active_matching_ids(
    controls: &Controls,
    filter: &str,
) -> Vec<(u64, Option<SystemTime>)> {
    let guard = lock_tabs(controls);
    if let Some(session) = guard.active_session() {
        return session.matching_with_previous_start(filter);
    }
    drop(guard);
    controls.hub.matching_ids(filter).0
}

pub(crate) fn active_tab_id(controls: &Controls) -> u64 {
    lock_tabs(controls).active_tab_id()
}

pub(crate) fn switch_tab(controls: &Controls, tab_id: u64) -> bool {
    lock_tabs(controls).switch_to(tab_id)
}

pub(crate) fn is_active_tab_read_only(controls: &Controls) -> bool {
    lock_tabs(controls).is_active_read_only()
}

pub(crate) fn session_tabs_version(controls: &Controls) -> u64 {
    lock_tabs(controls).version()
}

pub(crate) fn session_tab_summaries(controls: &Controls, live_count: usize) -> Vec<TabSummary> {
    lock_tabs(controls).summaries(live_count)
}

pub(crate) fn baseline_key_for_controls(controls: &Controls) -> Option<(u64, u64)> {
    lock_tabs(controls).baseline_key()
}

pub(crate) fn baseline_id_for_active_tab(controls: &Controls) -> Option<u64> {
    let store = lock_tabs(controls);
    store.baseline_id_for_tab(store.active_tab_id())
}

/// Returns `true` and notifies the user if the active tab is a read-only imported tab.
pub(crate) fn guard_read_only_tab(controls: &Controls) -> bool {
    if is_active_tab_read_only(controls) {
        set_status(controls, StatusMsg::ReadOnlyTab);
        true
    } else {
        false
    }
}

/// Resolves the baseline flow for line-level diff, supporting both same-tab and cross-tab comparison.
pub(crate) fn resolve_baseline_flow(
    controls: &Controls,
    selected_id: Option<u64>,
    fallback_baseline: Option<u64>,
) -> Option<session::Flow> {
    let (active_tab, base_ref) = {
        let store = lock_tabs(controls);
        (store.active_tab_id(), store.baseline_ref().cloned())
    };
    if let Some(base) = base_ref {
        if base.tab_id == active_tab && selected_id == Some(base.flow_id) {
            return None;
        }
        if base.tab_id == LIVE_TAB_ID {
            return controls
                .hub
                .with_session(|session| session.deferred_hydration(base.flow_id))
                .map(session::DeferredFlowHydration::hydrate)
                .or(Some(base.snapshot));
        }
        return Some(base.snapshot);
    }
    let base_id = fallback_baseline.filter(|&id| selected_id != Some(id))?;
    hydrated_active_flow(controls, base_id)
}

#[derive(Clone)]
pub(crate) struct SessionTabBarProps {
    pub(crate) tabs: Signal<Vec<TabSummary>>,
    pub(crate) active_tab: Signal<u64>,
    pub(crate) controls: Arc<Controls>,
    pub(crate) selected: Signal<Option<u64>>,
    pub(crate) baseline: Signal<Option<u64>>,
    pub(crate) compose: Compose,
    pub(crate) seq_builder: SeqBuilder,
}

fn reset_tab_selection(props: &SessionTabBarProps) {
    props.selected.set(None);
    reset_compose(props.compose);
    close_sequence_diagram(props.seq_builder);
}

fn switch_active_tab(props: &SessionTabBarProps, tab_id: u64) {
    let changed = {
        let mut store = lock_tabs(&props.controls);
        let prev = store.active_tab_id();
        store.switch_to(tab_id) && prev != tab_id
    };
    if changed {
        props.active_tab.set(tab_id);
        reset_tab_selection(props);
        props
            .baseline
            .set(baseline_id_for_active_tab(&props.controls));
    }
}

fn close_imported_tab(props: &SessionTabBarProps, tab_id: u64) {
    let (closed, next_active, next_baseline) = {
        let mut store = lock_tabs(&props.controls);
        let prev = store.active_tab_id();
        let closed = store.close_tab(tab_id);
        let next = store.active_tab_id();
        let base = store.baseline_id_for_tab(next);
        (closed && prev == tab_id, next, base)
    };
    props.active_tab.set(next_active);
    props.baseline.set(next_baseline);
    if closed {
        reset_tab_selection(props);
    }
}

fn restore_active_tab_to_live(props: &SessionTabBarProps, tab_id: u64) {
    if restore_tab_flows_to_live(&props.controls, tab_id).is_some() {
        props.active_tab.set(LIVE_TAB_ID);
        reset_tab_selection(props);
        props
            .baseline
            .set(baseline_id_for_active_tab(&props.controls));
    }
}

pub(crate) fn restore_active_imported_tab(
    controls: &Controls,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    compose: Compose,
    seq_builder: SeqBuilder,
) {
    let tab_id = active_tab_id(controls);
    if restore_tab_flows_to_live(controls, tab_id).is_some() {
        selected.set(None);
        reset_compose(compose);
        close_sequence_diagram(seq_builder);
        baseline.set(baseline_id_for_active_tab(controls));
    }
}

fn session_tab_restore_button(props: SessionTabBarProps) -> impl IntoElement {
    let active_tab = props.active_tab;
    let tabs_sig = props.tabs;
    when(
        move || active_tab.get() != LIVE_TAB_ID,
        move || {
            let p = props.clone();
            let active_empty = move || {
                let cur = active_tab.get();
                tabs_sig.with(|list| {
                    list.iter()
                        .find(|t| t.id == cur)
                        .is_none_or(|t| t.count == 0)
                })
            };
            view()
                .flex_shrink_0()
                .tooltip(label_tip(
                    "将当前只读会话中的全部流量（含星标、备注、标记、颜色、连接信息与规则命中）恢复到实时会话",
                    "Restore all flows from this tab (pins, comments, markers, colors, conn info & rule hits) into Live session",
                ))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .disabled(active_empty)
                        .disabled_style(|s| s.opacity(0.45))
                        .border_color(accent_blue_border())
                        .bg(accent_blue_soft())
                        .hover(|s| s.bg(accent_blue_soft_hover()))
                        .on_press(move || {
                            let tab_id = active_tab.get_untracked();
                            restore_active_tab_to_live(&p, tab_id);
                        })
                        .child(glyph_px(
                            11.0,
                            || Glyph::Refresh,
                            || color(accent_blue_text()),
                        ))
                        .child(
                            compact_control_text(
                                tr("恢复到主会话", "Restore to live session"),
                                TEXT_XS,
                            )
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(accent_blue_text()),
                        ),
                )
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn session_tab_replay_mock_button(props: SessionTabBarProps) -> impl IntoElement {
    let active_tab = props.active_tab;
    let tabs_sig = props.tabs;
    let profiles = use_context::<ProfileSignals>();
    let controls = props.controls.clone();
    when(
        move || {
            let cur = active_tab.get();
            cur != LIVE_TAB_ID
                && tabs_sig.with(|list| list.iter().any(|t| t.id == cur && t.has_source_har))
        },
        move || {
            let c = controls.clone();
            view()
                .flex_shrink_0()
                .tooltip(label_tip(
                    "为该 HAR 文件中的域名一键添加并启用 replay-har 离线回放规则（未命中时回源）",
                    "Append and enable a replay-har offline mock rule for this HAR file (fallback to origin on miss)",
                ))
                .child(
                    ui_button(ButtonVariant::Outline, ControlSize::Xs)
                        .border_color(accent_blue_border())
                        .bg(bg_control())
                        .hover(|s| s.bg(bg_control_hover()))
                        .on_press(move || {
                            let tab_id = active_tab.get_untracked();
                            let _ = enable_replay_har_for_tab(&c, tab_id, profiles);
                        })
                        .child(glyph_px(
                            11.0,
                            || Glyph::RuleMap,
                            || color(accent_blue_text()),
                        ))
                        .child(
                            compact_control_text(tr("作为 Mock 回放", "Replay as Mock"), TEXT_XS)
                                .font_weight(UI_WEIGHT_MEDIUM)
                                .text_color(fg_primary()),
                        ),
                )
        },
    )
}

/// Compact session tab bar rendered above the flow list only when >= 1 imported tab is open.
pub(crate) fn session_tab_bar() -> impl IntoElement {
    let Some(props) = use_context::<SessionTabBarProps>() else {
        return view().into_element();
    };
    let tabs_sig = props.tabs;
    when(
        move || tabs_sig.with(|list| list.len() > 1),
        move || {
            let props = props.clone();
            let restore_props = props.clone();
            #[cfg(not(target_arch = "wasm32"))]
            let replay_props = props.clone();
            let row = ui_row()
                .w_full()
                .h(px(32.0))
                .flex_shrink_0()
                .bg(bg_chrome())
                .border_b_1()
                .border_b_color(border_strong())
                .px_2()
                .gap_2()
                .items_center()
                .child(
                    view().flex_1().min_w(px(0.0)).child(
                        scroll()
                            .w_full()
                            .horizontal()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .child(
                                tabs()
                                    .orientation(Axis::Horizontal)
                                    .accessibility_label(tr_opt("会话标签页", "Session tabs"))
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .child(each(
                                        move || props.tabs.get(),
                                        |tab| tab.id,
                                        move |item, _index| session_tab_chip(props.clone(), item),
                                    )),
                            ),
                    ),
                );
            let row = desktop_child!(row, session_tab_replay_mock_button(replay_props));
            row.child(session_tab_restore_button(restore_props))
        },
    )
    .into_element()
}

fn tab_label_text(tab: &TabSummary, langs: Signal<Option<Lang>>, with_count: bool) -> SharedString {
    let label = if tab.read_only {
        tab.name.as_str()
    } else {
        t(ui_lang(langs), "实时会话", "Live")
    };
    if with_count {
        format!("{label} ({})", tab.count).into()
    } else {
        label.to_string().into()
    }
}

fn session_tab_chip(props: SessionTabBarProps, item: ReadSignal<TabSummary>) -> impl IntoElement {
    let tab_id = item.with_untracked(|t| t.id);
    let is_ro = item.with_untracked(|t| t.read_only);
    let active_tab = props.active_tab;
    let close_props = props.clone();

    ui_row()
        .flex_shrink_0()
        .h(px(ControlSize::Xs.height()))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(move || {
            ui_pick(
                active_tab.get() == tab_id,
                accent_blue_border(),
                AdaptiveColor::TRANSPARENT,
            )
        })
        .bg(move || {
            ui_pick(
                active_tab.get() == tab_id,
                bg_card(),
                AdaptiveColor::TRANSPARENT,
            )
        })
        .hover(|s| s.bg(bg_control_hover()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .child(session_tab_button(props, item, tab_id, is_ro))
        .child(when(
            move || is_ro,
            move || session_tab_close_button(close_props.clone(), tab_id),
        ))
}

fn session_tab_button(
    props: SessionTabBarProps,
    item: ReadSignal<TabSummary>,
    tab_id: u64,
    is_ro: bool,
) -> impl IntoElement {
    let active_tab = props.active_tab;
    let langs = ui_langs();
    tab()
        .selected(move || active_tab.get() == tab_id)
        .h_full()
        .pl_2()
        .pr(px(ui_pick(is_ro, 4.0, 8.0)))
        .rounded(px(RADIUS_MD))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .flex_row()
        .items_center()
        .gap_1p5()
        .on_press(move |_: &()| switch_active_tab(&props, tab_id))
        .child(when(
            move || !is_ro,
            move || {
                view()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded_full()
                    .bg(move || ui_pick(active_tab.get() == tab_id, status_ok_fg(), fg_muted()))
            },
        ))
        .child(
            view()
                .flex_shrink_0()
                .tooltip(ui_tooltip(move || {
                    item.with(|tab| tab_label_text(tab, langs, false))
                }))
                .child(
                    text(move || item.with(|tab| tab_label_text(tab, langs, true)))
                        .max_w(px(172.0))
                        .number_of_lines(1)
                        .text_overflow(EllipsizeMode::Middle)
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || {
                            ui_pick(active_tab.get() == tab_id, fg_primary(), fg_secondary())
                        }),
                ),
        )
        .child(when(
            move || is_ro,
            move || {
                view()
                    .px_1()
                    .py_0p5()
                    .rounded(px(RADIUS_SM))
                    .bg(bg_control())
                    .child(
                        ui_xs(tr("只读", "RO"))
                            .font_weight(UI_WEIGHT_MEDIUM)
                            .text_color(fg_muted()),
                    )
            },
        ))
}

fn session_tab_close_button(props: SessionTabBarProps, tab_id: u64) -> impl IntoElement {
    view()
        .mr(px(2.0))
        .tooltip(label_tip("关闭导入标签", "Close imported tab"))
        .child(
            button()
                .w(px(ControlSize::Xs.height()))
                .h(px(ControlSize::Xs.height()))
                .rounded(px(RADIUS_SM))
                .flex_row()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(bg_control_hover()))
                .active(|s| s.bg(bg_control_active()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
                .focus_visible(apply_focus_ring)
                .accessibility_label(tr_opt("关闭标签", "Close tab"))
                .on_press(move |_: &()| close_imported_tab(&props, tab_id))
                .child(glyph_px(10.0, || Glyph::Close, || color(fg_muted()))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_session(host: &str, path: &str, status: u16, body: &[u8]) -> session::Session {
        let mut s = session::Session::default();
        let id = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "GET".to_string(),
            host: host.to_string(),
            path: path.to_string(),
            url: format!("https://{host}{path}"),
            request_headers: vec![("Host".to_string(), host.to_string())],
        });
        s.set_response(
            id,
            status,
            vec![("Content-Type".to_string(), "application/json".to_string())],
            Some(session::Protocol::Http11),
        );
        s.append_body(id, Direction::Response, body);
        s.mark_finished(id);
        s
    }

    #[test]
    fn tab_creation_and_display_name() {
        assert_eq!(
            tab_display_name("/tmp/prod-capture.har"),
            "prod-capture.har"
        );
        assert_eq!(tab_display_name("session.chlsj"), "session.chlsj");
        assert_eq!(tab_display_name("   "), "import.har");

        let mut store = SessionTabsStore::new();
        assert_eq!(store.active_tab_id(), LIVE_TAB_ID);
        assert!(!store.is_active_read_only());

        let s1 = sample_session("api.example.com", "/v1/users", 200, br#"{"v":1}"#);
        let id1 = store.open_session("prod.har".into(), s1).expect("open tab");
        assert_eq!(id1, 1);
        assert_eq!(store.active_tab_id(), id1);
        assert!(store.is_active_read_only());
        assert_eq!(store.imported_count(), 1);

        let summaries = store.summaries(5);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].id, LIVE_TAB_ID);
        assert_eq!(summaries[0].count, 5);
        assert!(!summaries[0].read_only);
        assert_eq!(summaries[1].id, id1);
        assert_eq!(summaries[1].name, "prod.har");
        assert_eq!(summaries[1].count, 1);
        assert!(summaries[1].read_only);
    }

    #[test]
    fn tab_cap_enforcement_blocks_ninth_until_one_closes() {
        let mut store = SessionTabsStore::new();
        let mut ids = Vec::new();
        for i in 0..MAX_IMPORTED_TABS {
            let s = sample_session("cap.test", &format!("/{i}"), 200, b"ok");
            let id = store
                .open_session(format!("cap-{i}.har"), s)
                .expect("within cap");
            ids.push(id);
        }
        assert_eq!(store.imported_count(), MAX_IMPORTED_TABS);

        let overflow = sample_session("cap.test", "/overflow", 200, b"no");
        assert_eq!(
            store.open_session("overflow.har".into(), overflow),
            Err(TabLimitError)
        );
        assert_eq!(store.imported_count(), MAX_IMPORTED_TABS);

        assert!(store.close_tab(ids[0]));
        assert_eq!(store.imported_count(), MAX_IMPORTED_TABS - 1);
        let next = sample_session("cap.test", "/after-close", 200, b"yes");
        assert!(store.open_session("after.har".into(), next).is_ok());
        assert_eq!(store.imported_count(), MAX_IMPORTED_TABS);
    }

    #[test]
    fn tab_switching_and_closing_fallback() {
        let mut store = SessionTabsStore::new();
        let id1 = store
            .open_session("a.har".into(), sample_session("a.test", "/a", 200, b"a"))
            .unwrap();
        let id2 = store
            .open_session("b.har".into(), sample_session("b.test", "/b", 200, b"b"))
            .unwrap();

        assert_eq!(store.active_tab_id(), id2);
        assert!(!store.switch_to(999));
        assert_eq!(store.active_tab_id(), id2);

        assert!(store.switch_to(LIVE_TAB_ID));
        assert!(!store.is_active_read_only());
        assert!(store.active_session().is_none());

        assert!(store.switch_to(id2));
        assert!(store.is_active_read_only());
        assert!(store.active_session().is_some());

        // Cannot close Live tab.
        assert!(!store.close_tab(LIVE_TAB_ID));
        // Closing active tab 2 falls back to tab 1.
        assert!(store.close_tab(id2));
        assert_eq!(store.active_tab_id(), id1);
        // Closing active tab 1 falls back to Live.
        assert!(store.close_tab(id1));
        assert_eq!(store.active_tab_id(), LIVE_TAB_ID);
        assert!(!store.is_active_read_only());
    }

    #[test]
    fn read_only_guard_and_cross_tab_baseline_diff_resolution() {
        let dir =
            std::env::temp_dir().join(format!("zniff-session-tabs-test-{}", std::process::id()));
        let ca = Arc::new(Ca::open(&dir).expect("ca"));
        let hub = Arc::new(new_desktop_hub(ca).expect("hub"));
        let _ = std::fs::remove_dir_all(&dir);

        // Add one flow to Live session (flow_id = 1).
        let live_id = hub.with_session(|s| {
            let id = s.open(session::FlowDraft {
                protocol: session::Protocol::Http11,
                method: "GET".into(),
                host: "api.example.com".into(),
                path: "/v1/items".into(),
                url: "https://api.example.com/v1/items".into(),
                request_headers: vec![],
            });
            s.set_response(
                id,
                200,
                vec![("Content-Type".into(), "application/json".into())],
                Some(session::Protocol::Http11),
            );
            s.append_body(id, Direction::Response, br#"{"source":"live"}"#);
            s.mark_finished(id);
            id
        });

        let controls = Arc::new(Controls {
            hub,
            capture: Mutex::new(None),
            status: Mutex::new(StatusMsg::Idle),
            running: Mutex::new(false),
            listen: Mutex::new(String::new()),
            listen_port: Mutex::new(8899),
            ca_status: Mutex::new(ca::CaStatus::NotInstalled),
            active_external_ca: Mutex::new(None),
            external_cas: Mutex::new(Vec::new()),
            use_system_proxy: Mutex::new(false),
            proxy_applied: Mutex::new(false),
            ops: Mutex::new(()),
            listen_all: Mutex::new(false),
            update_state: Mutex::new(UpdateState::default()),
            redact_export: Mutex::new(false),
            redact_strict: Mutex::new(false),
            redact_fields: Mutex::new(String::new()),
            relay_url: Mutex::new(String::new()),
            relay_token: Mutex::new(String::new()),
            update_mirror_url: Mutex::new(String::new()),
            commercial_enabled: Mutex::new(license::is_commercial_build()),
            license: Mutex::new(if license::is_commercial_build() {
                license::LicenseSummary::default()
            } else {
                license::LicenseSummary::unrestricted()
            }),
            #[cfg(not(target_arch = "wasm32"))]
            trial_started_at: Mutex::new(0),
            #[cfg(not(target_arch = "wasm32"))]
            license_pubkey: Mutex::new(license::default_public_key()),
            #[cfg(not(target_arch = "wasm32"))]
            relay_push: Mutex::new(None),
            #[cfg(not(target_arch = "wasm32"))]
            reverse_capture: Mutex::new(None),
            #[cfg(not(target_arch = "wasm32"))]
            reverse_error: Mutex::new(String::new()),
            toast_seq: std::sync::atomic::AtomicU64::new(0),
            toast_queue: Mutex::new(Vec::new()),
            config_error: Mutex::new(None),
            config_path: Mutex::new(String::new()),
            pending_replay_diff: Mutex::new(None),
            pending_action_run: Mutex::new(None),
            session_tabs: Mutex::new(SessionTabsStore::new()),
        });

        // Live tab is not read-only.
        assert!(!guard_read_only_tab(&controls));

        // Open an imported tab with a flow that also has flow_id = 1.
        let imported = sample_session(
            "api.example.com",
            "/v1/items",
            200,
            br#"{"source":"imported"}"#,
        );
        let tab_id = {
            let mut store = controls.session_tabs.lock().unwrap();
            store.open_session("prod.har".into(), imported).unwrap()
        };

        // Imported tab triggers read-only guard.
        assert!(guard_read_only_tab(&controls));
        assert_eq!(lock_status(&controls), StatusMsg::ReadOnlyTab);

        // Set imported flow #1 as baseline.
        let imported_flow = with_active_session(&controls, |s| s.hydrated(1)).unwrap();
        {
            let mut store = controls.session_tabs.lock().unwrap();
            store.set_baseline_ref(tab_id, imported_flow);
        }

        // On the imported tab, diffing flow #1 against itself returns None.
        assert!(resolve_baseline_flow(&controls, Some(1), Some(1)).is_none());
        assert_eq!(baseline_id_for_active_tab(&controls), Some(1));

        // Switch back to Live tab: baseline_id_for_active_tab is None (no false row mark on Live #1),
        // yet resolve_baseline_flow resolves the imported tab's flow #1 for cross-tab diff!
        {
            let mut store = controls.session_tabs.lock().unwrap();
            assert!(store.switch_to(LIVE_TAB_ID));
        }
        assert_eq!(baseline_id_for_active_tab(&controls), None);
        let resolved = resolve_baseline_flow(&controls, Some(live_id), None)
            .expect("cross-tab baseline should resolve");
        assert_eq!(resolved.response_body, br#"{"source":"imported"}"#);

        // Closing the imported tab clears its baseline reference.
        {
            let mut store = controls.session_tabs.lock().unwrap();
            assert!(store.close_tab(tab_id));
        }
        assert!(resolve_baseline_flow(&controls, Some(live_id), None).is_none());
    }
}
