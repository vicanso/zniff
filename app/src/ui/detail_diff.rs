#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::detail_diff::{diff_ignore_ws_toggle, diff_key, diff_legend};

pub(crate) fn diff_card(
    shown: Shown,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    folded: Signal<u8>,
) -> impl IntoElement {
    let langs = ui_langs();
    let diff = zniff_ui::detail_diff::DiffCardSignals {
        old_value: shown.diff_old,
        new_value: shown.diff_new,
        loading: shown.diff_loading,
        scope: shown.diff_scope,
        baseline_label: shown.diff_baseline_label,
        current_id: selected,
        folded,
    };
    zniff_ui::detail_diff::diff_card_view(diff, move || {
        controls
            .session_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear_baseline();
        baseline.set(None);
        set_status(&controls, StatusMsg::BaselineCleared);
        publish_detail_for_controls(
            &shown,
            &controls,
            selected.get_untracked(),
            ui_lang(langs),
            None,
        );
    })
}
