//! Shared web cursor-pagination state machine, URL builder, and "Load older flows" bar.

#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) struct WebPaginationSnapshot {
    pub(crate) has_more_older: bool,
    pub(crate) oldest_id: Option<u64>,
    pub(crate) total_matching: usize,
    pub(crate) loaded_count: usize,
    pub(crate) loading_older: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) struct WebPageMeta {
    pub(crate) total_matching: usize,
    pub(crate) session_total: Option<usize>,
    pub(crate) session_epoch: Option<u64>,
    pub(crate) has_more_older: bool,
    pub(crate) oldest_id: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) struct WebFlowsPagination {
    pub(crate) has_more_older: bool,
    pub(crate) oldest_id: Option<u64>,
    pub(crate) total_matching: usize,
    pub(crate) loaded_count: usize,
    pub(crate) loading_older: bool,
    older_pages_loaded: bool,
    older_has_more: bool,
    active_filter: String,
    session_epoch: Option<u64>,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl WebFlowsPagination {
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn snapshot(&self) -> WebPaginationSnapshot {
        WebPaginationSnapshot {
            has_more_older: self.has_more_older,
            oldest_id: self.oldest_id,
            total_matching: self.total_matching,
            loaded_count: self.loaded_count,
            loading_older: self.loading_older,
        }
    }

    pub(crate) fn build_flows_url(
        filter: &str,
        before_id: Option<u64>,
        limit: Option<usize>,
    ) -> String {
        let mut params = Vec::new();
        let trimmed = filter.trim();
        if !trimmed.is_empty() {
            params.push(format!("filter={}", url_encode_query_component(trimmed)));
        }
        if let Some(cursor) = before_id {
            params.push(format!("before_id={cursor}"));
        }
        if let Some(cap) = limit {
            params.push(format!("limit={}", cap.clamp(1, 2000)));
        }
        if params.is_empty() {
            "api/flows".to_string()
        } else {
            format!("api/flows?{}", params.join("&"))
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn begin_loading_older(&mut self) -> Option<(u64, String, Option<u64>)> {
        if self.loading_older || !self.has_more_older {
            return None;
        }
        let cursor = self.oldest_id?;
        self.loading_older = true;
        Some((cursor, self.active_filter.clone(), self.session_epoch))
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn cancel_loading_older(&mut self) {
        self.loading_older = false;
    }

    pub(crate) fn reset_for_clear(&mut self) {
        self.has_more_older = false;
        self.oldest_id = None;
        self.total_matching = 0;
        self.loaded_count = 0;
        self.loading_older = false;
        self.older_pages_loaded = false;
        self.older_has_more = false;
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn observe_server_epoch(&mut self, epoch: u64) {
        if self.session_epoch.is_some_and(|prev| prev != epoch) {
            self.reset_for_clear();
        }
        self.session_epoch = Some(epoch);
    }

    pub(crate) fn apply_tail_page(
        &mut self,
        session: &mut session::Session,
        filter: &str,
        tail: Vec<session::CachedFlowView>,
        meta: WebPageMeta,
    ) {
        let trimmed = filter.trim();
        let filter_changed = self.active_filter != trimmed;
        let epoch_changed = matches!(
            (self.session_epoch, meta.session_epoch),
            (Some(prev), Some(next)) if prev != next
        );
        let retain_older = self.older_pages_loaded
            && !filter_changed
            && !epoch_changed
            && meta.total_matching > 0
            && meta.has_more_older;
        if filter_changed || epoch_changed {
            self.loading_older = false;
        }
        session.apply_tail_cached_views(tail, retain_older);
        if let Some(total) = meta.session_total {
            session.set_cached_total(Some(total));
        }
        self.active_filter = trimmed.to_string();
        if meta.session_epoch.is_some() {
            self.session_epoch = meta.session_epoch;
        }
        self.total_matching = meta.total_matching;
        self.loaded_count = session.cached_len();
        self.oldest_id = session.first_flow_id().or(meta.oldest_id);
        if retain_older {
            self.has_more_older = meta.has_more_older
                && self.older_has_more
                && self.loaded_count < meta.total_matching;
        } else {
            self.older_pages_loaded = false;
            self.older_has_more = meta.has_more_older;
            self.has_more_older = meta.has_more_older;
        }
    }

    pub(crate) fn apply_older_page(
        &mut self,
        session: &mut session::Session,
        expected_filter: &str,
        expected_epoch: Option<u64>,
        older: Vec<session::CachedFlowView>,
        meta: WebPageMeta,
    ) -> bool {
        let filter_ok = self.active_filter == expected_filter.trim();
        let state_epoch_ok = !matches!(
            (expected_epoch, self.session_epoch),
            (Some(exp), Some(cur)) if exp != cur
        );
        let page_epoch_ok = !matches!(
            (expected_epoch, meta.session_epoch),
            (Some(exp), Some(cur)) if exp != cur
        );
        if !filter_ok || !state_epoch_ok || !page_epoch_ok {
            self.loading_older = false;
            return false;
        }
        session.merge_older_cached_views(older);
        if let Some(total) = meta.session_total {
            session.set_cached_total(Some(total));
        }
        if meta.session_epoch.is_some() {
            self.session_epoch = meta.session_epoch;
        }
        self.older_pages_loaded = true;
        self.older_has_more = meta.has_more_older;
        self.total_matching = meta.total_matching;
        self.loaded_count = session.cached_len();
        self.oldest_id = session.first_flow_id().or(meta.oldest_id);
        self.has_more_older = meta.has_more_older && self.loaded_count < meta.total_matching;
        self.loading_older = false;
        true
    }
}

#[derive(Clone)]
pub(crate) struct WebPaginationSignals {
    pub(crate) has_more_older: Signal<bool>,
    pub(crate) oldest_id: Signal<Option<u64>>,
    pub(crate) total_matching: Signal<usize>,
    pub(crate) loaded_count: Signal<usize>,
    pub(crate) loading_older: Signal<bool>,
    pub(crate) on_load_older: Rc<dyn Fn()>,
}

#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
impl WebPaginationSignals {
    pub(crate) fn new(on_load_older: Rc<dyn Fn()>) -> Self {
        Self {
            has_more_older: signal(false),
            oldest_id: signal(None),
            total_matching: signal(0),
            loaded_count: signal(0),
            loading_older: signal(false),
            on_load_older,
        }
    }

    pub(crate) fn sync_from(&self, snap: WebPaginationSnapshot) {
        let sync_bool = |sig: Signal<bool>, val: bool| {
            if sig.get_untracked() != val {
                sig.set(val);
            }
        };
        let sync_usize = |sig: Signal<usize>, val: usize| {
            if sig.get_untracked() != val {
                sig.set(val);
            }
        };
        sync_bool(self.has_more_older, snap.has_more_older);
        if self.oldest_id.get_untracked() != snap.oldest_id {
            self.oldest_id.set(snap.oldest_id);
        }
        sync_usize(self.total_matching, snap.total_matching);
        sync_usize(self.loaded_count, snap.loaded_count);
        sync_bool(self.loading_older, snap.loading_older);
    }
}

pub(crate) fn web_older_flows_banner() -> impl IntoElement {
    let Some(sigs) = use_context::<WebPaginationSignals>() else {
        return view().into_element();
    };
    let langs = ui_langs();
    let (show_s, txt_s, tip_s, dis_s, btn_lbl_s, act_s) = (
        sigs.clone(),
        sigs.clone(),
        sigs.clone(),
        sigs.clone(),
        sigs.clone(),
        sigs,
    );
    when(
        move || show_s.has_more_older.get() || show_s.loading_older.get(),
        move || {
            let txt_c = txt_s.clone();
            let tip_c = tip_s.clone();
            let dis_c = dis_s.clone();
            let lbl_c = btn_lbl_s.clone();
            let act_c = act_s.clone();
            ui_row()
                .w_full()
                .min_h(px(30.0))
                .px_3()
                .py_1()
                .flex_shrink_0()
                .justify_between()
                .gap_2()
                .bg(bg_chrome())
                .border_b_1()
                .border_b_color(border_strong())
                .child(
                    text(move || -> SharedString {
                        let loaded = present::format_thousands(txt_c.loaded_count.get() as u64);
                        let total = present::format_thousands(txt_c.total_matching.get() as u64);
                        match ui_lang(langs) {
                            Lang::Zh => format!("已加载 {loaded} / {total} 条匹配流量").into(),
                            Lang::En => format!("Loaded {loaded} of {total} matching flows").into(),
                        }
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .number_of_lines(1)
                    .text_overflow(EllipsizeMode::Tail)
                    .tabular_nums()
                    .text_size(move || scaled_px(TEXT_XS))
                    .text_color(fg_muted()),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .tooltip(ui_tooltip(move || -> SharedString {
                            let oldest = tip_c
                                .oldest_id
                                .get()
                                .map(|id| format!(" (#{id})"))
                                .unwrap_or_default();
                            match ui_lang(langs) {
                                Lang::Zh => format!(
                                    "按游标加载更早历史记录{oldest}，不中断实时新流量更新"
                                )
                                .into(),
                                Lang::En => format!(
                                    "Load older history by cursor{oldest} while keeping live tail updates"
                                )
                                .into(),
                            }
                        }))
                        .child(
                            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                                .h(move || scaled_chrome_px(24.0))
                                .px_2p5()
                                .disabled(move || dis_c.loading_older.get())
                                .accessibility_label(tr_opt("加载更早流量", "Load older flows"))
                                .on_press(move || {
                                    if !act_c.loading_older.get_untracked() {
                                        (act_c.on_load_older)();
                                    }
                                })
                                .child(
                                    control_text(move || -> SharedString {
                                        if lbl_c.loading_older.get() {
                                            t(ui_lang(langs), "正在加载…", "Loading…").into()
                                        } else {
                                            t(ui_lang(langs), "加载更早流量", "Load older flows")
                                                .into()
                                        }
                                    })
                                    .text_size(move || scaled_chrome_px(TEXT_XS)),
                                ),
                        ),
                )
        },
    )
    .into_element()
}
