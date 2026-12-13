#[allow(unused_imports)]
use super::*;

#[allow(unused_imports)]
pub(crate) use zniff_ui::llm_view::{
    LlmCopyKind, format_metrics_chips, format_tool_args, tool_call_item_key,
};

pub(crate) fn llm_stream_panel(
    summary: Signal<Option<llm_stream::LlmStreamSummary>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    zniff_ui::llm_view::llm_stream_panel(summary, move |kind, payload| {
        set_clipboard(payload);
        let msg = match kind {
            LlmCopyKind::Thinking => StatusMsg::CopiedThinking,
            LlmCopyKind::Message => StatusMsg::CopiedMessage,
            LlmCopyKind::ToolArgs => StatusMsg::CopiedToolArgs,
        };
        set_status(&controls, msg);
    })
}
