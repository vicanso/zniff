#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::json_tree::*;

pub(crate) fn json_tree_body(
    json: Signal<Option<JsonBody>>,
    search: Signal<String>,
    side: Side,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let _ = side;
    zniff_ui::json_tree::json_tree_panel(json, search, move |payload| {
        set_clipboard(payload);
        set_status(&controls, StatusMsg::CopiedJsonValue);
    })
}
