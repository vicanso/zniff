#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::body_search::{
    BodySearchSignals, body_search_empty_state, body_search_hit_count, body_search_width,
    filtered_form_lines, filtered_plain_body, next_paged_match_offset,
};

fn find_next_body_match_page(
    shown: Shown,
    controls: &Controls,
    selected: Signal<Option<u64>>,
    response: bool,
    query: &str,
) -> Option<usize> {
    if query.trim().is_empty() {
        return None;
    }
    let id = selected.get()?;
    let flow = with_active_session(controls, |s| s.hydrated(id))?;
    let (raw, headers, window) = if response {
        (
            &flow.response_body,
            &flow.response_headers,
            shown.response_window.get(),
        )
    } else {
        (
            &flow.request_body,
            &flow.request_headers,
            shown.request_window.get(),
        )
    };
    let utf8 = std::str::from_utf8(raw).ok()?;
    let full = if shown.pretty.get() {
        present::pretty_body(present::content_type(headers), utf8)
    } else {
        utf8.to_string()
    };
    next_paged_match_offset(&full, window, query)
}

fn jump_next_body_match(
    shown: Shown,
    controls: &Controls,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    response: bool,
    query: &str,
) {
    let Some(id) = selected.get() else {
        return;
    };
    if let Some(next_offset) = find_next_body_match_page(shown, controls, selected, response, query)
    {
        if response {
            shown.response_offset.set(next_offset);
        } else {
            shown.request_offset.set(next_offset);
        }
        publish_detail_for_controls(
            &shown,
            controls,
            Some(id),
            ui_lang(ui_langs()),
            baseline.get(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn body_search_box(
    search: Signal<String>,
    body: Signal<String>,
    hex: Signal<Vec<u8>>,
    form: Signal<Vec<HeaderLine>>,
    json: Signal<Option<JsonBody>>,
    tree_flag: Signal<bool>,
    shown: Shown,
    response: bool,
    controls: Arc<Controls>,
    selected: Signal<Option<u64>>,
    baseline: Signal<Option<u64>>,
    is_paged: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let check_controls = controls.clone();
    let has_other_page = computed(move || {
        is_paged()
            && find_next_body_match_page(shown, &check_controls, selected, response, &search.get())
                .is_some()
    });
    zniff_ui::body_search::body_search_view(
        BodySearchSignals {
            search,
            body,
            hex,
            form,
            json,
            tree_flag,
            pane_width: shown.pane_width,
        },
        is_paged,
        has_other_page,
        move || {
            jump_next_body_match(
                shown,
                &controls,
                selected,
                baseline,
                response,
                &search.get(),
            );
        },
    )
}
