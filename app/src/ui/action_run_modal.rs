//! Modal dialog rendering `onAction(ctx)` script summary and declarative `view`.

#[allow(unused_imports)]
use super::*;

use crate::script_spec::{PreviewCardNode, ScriptActionReport};

/// Modal state payload produced when an `Action` script completes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActionRunModalData {
    pub(crate) script_id: String,
    pub(crate) summary: String,
    pub(crate) view: Vec<PreviewCardNode>,
    pub(crate) duration_ms: u64,
}

impl From<ScriptActionReport> for ActionRunModalData {
    fn from(report: ScriptActionReport) -> Self {
        Self {
            script_id: report.script_id,
            summary: report.summary,
            view: report.view,
            duration_ms: report.duration_ms,
        }
    }
}

/// Modal dialog presenting declarative `onAction(ctx)` output from Scripts Window or Command Palette.
pub(crate) fn action_run_modal(
    data: Signal<Option<ActionRunModalData>>,
    selected: Signal<Option<u64>>,
    profiles: ProfileSignals,
) -> impl IntoElement {
    ui_modal(
        move || data.with(Option::is_some),
        tr_opt("脚本动作报告", "Script Action Report"),
        move || data.set(None),
    )
    .width(360.0, 720.0)
    .header(move || {
        let Some(current) = data.get() else {
            return view().into_element();
        };
        let extra = view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(ui_badge(
                format!("@{}", current.script_id),
                BadgeTone::Accent,
            ))
            .child(
                text(format!("{} ms", current.duration_ms))
                    .tabular_nums()
                    .text_size(px(TEXT_XS))
                    .text_color(fg_muted()),
            );
        ui_modal_header(
            tr("脚本动作报告", "Script Action Report"),
            Some(extra.into_element()),
            move || data.set(None),
        )
        .into_element()
    })
    .footer(move || {
        ui_modal_close_footer(
            Some(("按 Esc 关闭", "Press Esc to close")),
            "关闭",
            "Close",
            move || data.set(None),
        )
        .into_element()
    })
    .render(move || {
        let Some(current) = data.get() else {
            return view().into_element();
        };
        let ctx = InspectActionCtx::for_inspector(
            selected,
            profiles.filter,
            Some(profiles.filter_enabled),
        )
        .with_after_action(move || data.set(None));
        let mut body = uncull_nested_scroll(view()).w_full().p_4().gap_3();
        if !current.summary.trim().is_empty() {
            body = body.child(
                view()
                    .w_full()
                    .p_2p5()
                    .rounded(px(RADIUS_MD))
                    .border_1()
                    .border_color(border_subtle())
                    .bg(bg_code())
                    .child(ui_selectable_text(
                        text(current.summary)
                            .text_size(scaled_px(TEXT_SM))
                            .text_color(fg_primary()),
                    )),
            );
        }
        for node in current.view {
            body = body.child(render_card_node(node, &ctx));
        }
        body.into_element()
    })
}
