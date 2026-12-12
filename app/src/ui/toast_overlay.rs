#[allow(unused_imports)]
use super::*;

fn is_warn_toast(item: ReadSignal<(u64, StatusMsg, ToastTransitionStatus)>) -> bool {
    item.with(|(_, msg, _)| msg.toast_kind() == Some(true))
}

pub(crate) fn toast_overlay(
    toast_shown: Signal<Vec<(u64, StatusMsg, ToastTransitionStatus)>>,
    toast_overlay_gen: Signal<u64>,
    toast_state: ToastStackState,
    toast_manager: Stored<ToastManager<u64, StatusMsg>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    each(
        move || {
            if toast_shown.with(Vec::is_empty) {
                Vec::new()
            } else {
                vec![toast_overlay_gen.get()]
            }
        },
        |id| *id,
        move |_, _| {
            let controls = controls.clone();
            overlay()
                .inset_0()
                .flex_col()
                .items_end()
                .justify_end()
                .pb(px(40.0))
                .pr(px(14.0))
                .pointer_events(PointerEvents::None)
                .child(
                    toast_stack()
                        .placement(Anchor::BottomRight)
                        .state(toast_state)
                        .close_on_escape(false)
                        .w(move || px((window().width.0 - 24.0).clamp(220.0, 380.0)))
                        .max_w(move || px((window().width.0 - 24.0).max(200.0)))
                        .pointer_events(PointerEvents::Auto)
                        .child(each(
                            toast_shown,
                            |(id, _, _)| *id,
                            move |item, _| {
                                toast_card(item, toast_manager, toast_shown, controls.clone())
                            },
                        )),
                )
        },
    )
}

fn toast_card(
    item: ReadSignal<(u64, StatusMsg, ToastTransitionStatus)>,
    toast_manager: Stored<ToastManager<u64, StatusMsg>>,
    toast_shown: Signal<Vec<(u64, StatusMsg, ToastTransitionStatus)>>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let id = item.with(|(id, _, _)| *id);
    let is_clear_undo = item.with(|(_, msg, _)| matches!(msg, StatusMsg::ClearedFlows { .. }));
    let dismiss_one = move || {
        let now = nsh_core::time::now();
        let next = toast_manager.with(|m| {
            m.dismiss(&id, now);
            m.visible(3)
                .map(|(id, data, status)| (*id, data.clone(), status))
                .collect::<Vec<_>>()
        });
        toast_shown.set(next);
    };
    let mut row = ui_row()
        .w_full()
        .px_3p5()
        .py_3()
        .gap_3()
        .child(toast_content(item, dismiss_one));
    if is_clear_undo {
        row = row.child(undo_clear_button(controls, dismiss_one));
    }
    row = row.child(
        ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
            .w(move || scaled_px(20.0))
            .h(move || scaled_px(20.0))
            .accessibility_label(tr_opt("关闭", "Dismiss"))
            .on_press(dismiss_one)
            .child(glyph_px(11.0, || Glyph::Close, || color(fg_muted()))),
    );
    let (enter_cls, exit_cls) = ui_pick(
        reduce_motion(),
        ("", ""),
        ("opacity-0 translate-y-2", "opacity-0 scale-95"),
    );
    toast()
        .transition_status(move || item.with(|(_, _, s)| *s))
        .swipe_direction(Some(nsh_base::SwipeDirection::Right))
        .on_dismiss_request(dismiss_one)
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(move || {
            if reduce_transparency() {
                border_high_contrast()
            } else {
                border_material()
            }
        })
        .bg(move || {
            if use_solid_surface(false) {
                MaterialTier::Popover.solid_bg()
            } else {
                MaterialTier::Popover.translucent_bg()
            }
        })
        .style_with(move |s| {
            if use_solid_surface(false) {
                s
            } else {
                s.backdrop_blur(px(MaterialTier::Popover.blur_radius()))
                    .backdrop_saturate(MaterialTier::Popover.saturate())
            }
        })
        .shadow_xl()
        .transition_all()
        .ease_spring(apple_spring_momentum())
        .starting_class(enter_cls)
        .ending_class(exit_cls)
        .child(row)
}

fn toast_content(
    item: ReadSignal<(u64, StatusMsg, ToastTransitionStatus)>,
    on_dismiss: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    ui_row()
        .flex_1()
        .min_w(px(0.0))
        .gap_3()
        .on_press(on_dismiss)
        .child(
            ui_row()
                .w(px(ControlSize::Md.height()))
                .h(px(ControlSize::Md.height()))
                .rounded(px(RADIUS_MD))
                .flex_shrink_0()
                .justify_center()
                .bg(move || ui_pick(is_warn_toast(item), status_warn_bg(), status_ok_bg()))
                .child(glyph_px(
                    16.0,
                    move || ui_pick(is_warn_toast(item), Glyph::Alert, Glyph::Check),
                    move || {
                        color(ui_pick(
                            is_warn_toast(item),
                            status_warn_fg(),
                            status_ok_fg(),
                        ))
                    },
                )),
        )
        .child(
            ui_col()
                .flex_1()
                .min_w(px(0.0))
                .gap(px(2.0))
                .child(
                    text(move || {
                        let lang = ui_lang(ui_langs());
                        item.with(|(_, msg, _)| msg.toast_title(lang).to_string())
                    })
                    .text_size(px(TEXT_MD))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_primary()),
                )
                .child(
                    ui_sm_text(move || {
                        let lang = ui_lang(ui_langs());
                        item.with(|(_, msg, _)| msg.text(lang))
                    })
                    .number_of_lines(3)
                    .text_overflow(EllipsizeMode::Middle)
                    .text_color(fg_secondary()),
                ),
        )
}

fn undo_clear_button(
    controls: Arc<Controls>,
    on_dismiss: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    ui_button(ButtonVariant::Secondary, ControlSize::Xs)
        .h(move || scaled_px(26.0))
        .px_2p5()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(accent_blue_border())
        .bg(accent_blue_soft())
        .hover(|s| s.bg(accent_blue_soft_hover()))
        .on_press(move || {
            undo_clear_captured(&controls);
            on_dismiss();
        })
        .child(
            ui_sm_text(tr("撤销", "Undo"))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(accent_blue_text()),
        )
}

pub(crate) fn tick_toasts(
    controls: &Controls,
    ws: super::app_shell::Ws,
    toast_ids: &mut [Option<u64>; 2],
) {
    let pending = std::mem::take(
        &mut *controls
            .toast_queue
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
    );
    let vis = |m: &mut ToastManager<u64, StatusMsg>| -> Vec<_> {
        m.visible(3)
            .map(|(id, data, st)| (*id, data.clone(), st))
            .collect()
    };
    if !pending.is_empty() {
        if ws.toast_shown.with_untracked(Vec::is_empty)
            && let Some((last_id, _)) = pending.last()
        {
            ws.toast_overlay_gen.set(*last_id);
        }
        let now = nsh_core::time::now();
        let next = ws.toast_manager.with(|m| {
            for (tid, msg) in pending {
                let (slot, ms) = match &msg {
                    StatusMsg::ClearedFlows { .. } => (Some(0usize), 5000),
                    StatusMsg::UiZoomChanged(_) => (Some(1usize), 1600),
                    StatusMsg::UpdateUpToDate(_)
                    | StatusMsg::UpdateAvailable(_)
                    | StatusMsg::UpdateCheckFailed(_) => (None, 4000),
                    _ => (None, 2800),
                };
                if let Some(i) = slot
                    && let Some(id) = toast_ids[i].replace(tid)
                {
                    m.dismiss(&id, now);
                }
                m.push(
                    tid,
                    msg,
                    ToastOptions::timeout(Some(Duration::from_millis(ms))),
                    now,
                );
            }
            vis(m)
        });
        ws.toast_shown.set(next);
    }
    let now = nsh_core::time::now();
    if let Some(next) = ws.toast_manager.with(|m| {
        m.advance(now, ws.toast_state.is_expanded())
            .changed
            .then(|| vis(m))
    }) {
        ws.toast_shown.set(next);
    }
}
