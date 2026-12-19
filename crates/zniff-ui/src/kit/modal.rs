//! Reusable modal dialog shells, responsive sizing bounds, and chrome bars built on `nsh_base::dialog()`.
//!
//! Example (scrollable dialog):
//! ```ignore
//! ui_modal(move || open.get(), tr_opt("快捷键", "Shortcuts"), move || open.set(false))
//!     .width(320.0, 520.0)
//!     .header(move || ui_modal_header(tr("快捷键", "Shortcuts"), None::<AnyElement>, move || open.set(false)).into_element())
//!     .footer(move || ui_modal_close_footer(Some(("Esc 关闭", "Esc to close")), "关闭", "Close", move || open.set(false)).into_element())
//!     .render(move || body.into_element())
//! ```
//! Example (fixed split modal for `wasm32`):
//! ```ignore
//! ui_modal(move || open.get(), tr_opt("脚本", "Scripts"), close)
//!     .viewport_ratio(0.92, 0.90, 320.0, 1180.0, 360.0, 780.0)
//!     .escape_when(nsh_core::keymap::When::Auto)
//!     .fixed_body()
//!     .header(move || header().into_element())
//!     .render(move || split_content().into_element())
//! ```

#[allow(unused_imports)]
use crate::prelude::*;
use crate::primitives::control_text;

use std::rc::Rc;

use super::button::ui_button;
use super::material::InsideModalSurface;
use super::surface::{
    ModalCardMotion, bind_escape_while, modal_backdrop_enter_spec, modal_backdrop_exit_spec,
    modal_card_enter_spec, modal_card_exit_spec, popover_dismiss_context, ui_modal_backdrop_with,
    ui_modal_card, ui_modal_close_button,
};
use super::tokens::{
    ButtonVariant, ControlSize, MOTION_EXIT_MS, TEXT_XS, TypeRole, apply_type_role,
};

type SlotBuilder = Rc<dyn Fn() -> AnyElement>;

/// Responsive width/height sizing specification for modal dialog cards.
#[derive(Debug, Clone, Copy)]
pub struct ModalBounds {
    pub min_w: f32,
    pub max_w: f32,
    pub margin_x: f32,
    pub min_h: f32,
    pub max_h: Option<f32>,
    pub margin_y: f32,
    pub ratio_w: Option<f32>,
    pub ratio_h: Option<f32>,
}

impl Default for ModalBounds {
    fn default() -> Self {
        Self::clamped(320.0, 520.0)
    }
}

impl ModalBounds {
    /// Standard width-clamped modal leaving 32px horizontal and 56px vertical viewport margins.
    pub const fn clamped(min_w: f32, max_w: f32) -> Self {
        Self {
            min_w,
            max_w,
            margin_x: 32.0,
            min_h: 240.0,
            max_h: None,
            margin_y: 56.0,
            ratio_w: None,
            ratio_h: None,
        }
    }

    /// Percentage-based responsive sizing clamped between min/max bounds (used for `wasm32` workspaces).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub const fn viewport_ratio(
        ratio_w: f32,
        ratio_h: f32,
        min_w: f32,
        max_w: f32,
        min_h: f32,
        max_h: f32,
    ) -> Self {
        Self {
            min_w,
            max_w,
            margin_x: 32.0,
            min_h,
            max_h: Some(max_h),
            margin_y: 48.0,
            ratio_w: Some(ratio_w),
            ratio_h: Some(ratio_h),
        }
    }

    fn resolve_width(self, win_w: f32) -> f32 {
        match self.ratio_w {
            Some(r) => (win_w * r).clamp(self.min_w, self.max_w),
            None => (win_w - self.margin_x).clamp(self.min_w, self.max_w),
        }
    }

    fn resolve_height(self, win_h: f32) -> f32 {
        match (self.ratio_h, self.max_h) {
            (Some(r), Some(max_h)) => (win_h * r).clamp(self.min_h, max_h),
            (Some(r), None) => (win_h * r).max(self.min_h),
            (None, Some(max_h)) => (win_h - self.margin_y).clamp(self.min_h, max_h),
            (None, None) => (win_h - self.margin_y).max(self.min_h),
        }
    }
}

fn seed_modal_enter_motion(backdrop_motion: Motion, card_motion: Motion) {
    backdrop_motion.value(MotionChannel::Opacity).set(0.0);
    card_motion.value(MotionChannel::Opacity).set(0.0);
    if !reduce_motion() {
        card_motion.value(MotionChannel::Scale).set(0.97);
        card_motion.value(MotionChannel::TranslateY).set(6.0);
    }
    play_modal_enter_motion(backdrop_motion, card_motion);
}

fn play_modal_enter_motion(backdrop_motion: Motion, card_motion: Motion) {
    let _ = backdrop_motion.play(modal_backdrop_enter_spec());
    let _ = card_motion.play(modal_card_enter_spec());
}

/// Renders the core `dialog()` + `overlay()` + `ui_modal_backdrop` shell with Escape,
/// popover dismissal, `InsideModalSurface` anti-stacking, and interruptible symmetric exit.
pub fn ui_modal_shell(
    open: impl Fn() -> bool + Copy + 'static,
    escape_when: nsh_core::keymap::When,
    a11y_label: impl IntoReactive<Option<SharedString>> + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
    top_padding: Option<f32>,
    render_card: impl Fn() -> View + 'static,
) -> impl IntoElement {
    modal_shell_core(
        open,
        escape_when,
        a11y_label,
        on_close,
        top_padding,
        true,
        render_card,
    )
}

/// Alert-dialog variant of [`ui_modal_shell`] whose backdrop press does not dismiss the dialog,
/// preserving iOS alert confirmation semantics alongside spring enter/exit transitions.
pub fn ui_alert_modal_shell(
    open: impl Fn() -> bool + Copy + 'static,
    escape_when: nsh_core::keymap::When,
    a11y_label: impl IntoReactive<Option<SharedString>> + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
    top_padding: Option<f32>,
    render_card: impl Fn() -> View + 'static,
) -> impl IntoElement {
    modal_shell_core(
        open,
        escape_when,
        a11y_label,
        on_close,
        top_padding,
        false,
        render_card,
    )
}

fn modal_shell_core(
    open: impl Fn() -> bool + Copy + 'static,
    escape_when: nsh_core::keymap::When,
    a11y_label: impl IntoReactive<Option<SharedString>> + Clone + 'static,
    on_close: impl Fn() + Clone + 'static,
    top_padding: Option<f32>,
    close_on_backdrop: bool,
    render_card: impl Fn() -> View + 'static,
) -> impl IntoElement {
    let esc_close = on_close.clone();
    bind_escape_while(open, escape_when, esc_close);
    let dismiss = popover_dismiss_context();

    let initial_open = open();
    let mounted = signal(initial_open);
    let exiting = signal(false);
    let epoch = signal(0_u64);
    let exit_timer = stored(None::<Spawned<()>>);
    let backdrop_motion = motion();
    let card_motion = motion();
    if initial_open {
        if let Some(d) = dismiss {
            d.dismiss();
        }
        seed_modal_enter_motion(backdrop_motion, card_motion);
    }
    let was_open = stored(initial_open);

    effect(move || {
        let is_open = open();
        let prev_open = was_open.replace(is_open);
        if is_open == prev_open {
            return;
        }
        untracked(|| {
            epoch.update(|n| *n = n.wrapping_add(1));
            if is_open {
                exit_timer.replace(None);
                exiting.set(false);
                if let Some(d) = dismiss {
                    d.dismiss();
                }
                if mounted.get_untracked() {
                    play_modal_enter_motion(backdrop_motion, card_motion);
                } else {
                    seed_modal_enter_motion(backdrop_motion, card_motion);
                    mounted.set(true);
                }
            } else if mounted.get_untracked() {
                if reduce_motion() {
                    exit_timer.replace(None);
                    exiting.set(false);
                    mounted.set(false);
                } else {
                    let my_epoch = epoch.get_untracked();
                    exiting.set(true);
                    let _ = backdrop_motion.play(modal_backdrop_exit_spec());
                    let _ = card_motion.play(modal_card_exit_spec());
                    exit_timer.replace(Some(set_timeout(
                        Duration::from_millis(MOTION_EXIT_MS as u64),
                        move || {
                            if epoch.get_untracked() == my_epoch && !open() {
                                exiting.set(false);
                                mounted.set(false);
                            }
                        },
                    )));
                }
            }
        });
    });

    when(
        move || mounted.get(),
        move || {
            provide_context(InsideModalSurface);
            provide_context(ModalCardMotion(card_motion));
            let cancel_dlg = on_close.clone();
            let cancel_ov = on_close.clone();
            let cancel_bg = on_close.clone();
            let backdrop = ui_modal_backdrop_with(backdrop_motion, move || {
                if close_on_backdrop {
                    cancel_bg();
                }
            });
            let host = if let Some(pt) = top_padding {
                view()
                    .w_full()
                    .h_full()
                    .flex_col()
                    .items_center()
                    .pt(px(pt))
                    .px_4()
                    .child(backdrop)
                    .child(render_card())
            } else {
                view()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .child(backdrop)
                    .child(render_card())
            }
            .pointer_events(move || {
                if exiting.get() {
                    PointerEvents::None
                } else {
                    PointerEvents::Auto
                }
            })
            .accessibility_elements_hidden(move || exiting.get());

            dialog()
                .animation(nsh_core::ModalAnimation::None)
                .close_on_escape(false)
                .auto_focus(move || !super::tokens::current_density().is_touch())
                .optional_label(a11y_label.clone())
                .on_cancel(cancel_dlg)
                .child(
                    overlay()
                        .inset_0()
                        .closing(move || exiting.get())
                        .on_cancel(cancel_ov)
                        .child(host),
                )
        },
    )
}

/// Fluent builder returned by [`ui_modal`].
pub struct UiModal<O, L, C> {
    open: O,
    label: L,
    on_close: C,
    escape_when: nsh_core::keymap::When,
    bounds: ModalBounds,
    fixed_body: bool,
    header: Option<SlotBuilder>,
    footer: Option<SlotBuilder>,
}

/// Starts a responsive modal dialog backed by `ui_modal_shell` and `ui_modal_card`.
pub fn ui_modal<O, L, C>(open: O, label: L, on_close: C) -> UiModal<O, L, C>
where
    O: Fn() -> bool + Copy + 'static,
    L: IntoReactive<Option<SharedString>> + Clone + 'static,
    C: Fn() + Clone + 'static,
{
    UiModal {
        open,
        label,
        on_close,
        escape_when: nsh_core::keymap::When::Always,
        bounds: ModalBounds::default(),
        fixed_body: false,
        header: None,
        footer: None,
    }
}

impl<O, L, C> UiModal<O, L, C>
where
    O: Fn() -> bool + Copy + 'static,
    L: IntoReactive<Option<SharedString>> + Clone + 'static,
    C: Fn() + Clone + 'static,
{
    /// Sets clamped width bounds while inheriting responsive viewport margins.
    pub fn width(mut self, min_w: f32, max_w: f32) -> Self {
        self.bounds.min_w = min_w;
        self.bounds.max_w = max_w;
        self
    }

    /// Sets full custom [`ModalBounds`].
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn bounds(mut self, bounds: ModalBounds) -> Self {
        self.bounds = bounds;
        self
    }

    /// Uses percentage-based viewport sizing clamped between min/max bounds.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn viewport_ratio(
        mut self,
        ratio_w: f32,
        ratio_h: f32,
        min_w: f32,
        max_w: f32,
        min_h: f32,
        max_h: f32,
    ) -> Self {
        self.bounds = ModalBounds::viewport_ratio(ratio_w, ratio_h, min_w, max_w, min_h, max_h);
        self
    }

    /// Overrides the `bind_escape_while` focus condition (`When::Auto` for input-heavy modals).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn escape_when(mut self, when: nsh_core::keymap::When) -> Self {
        self.escape_when = when;
        self
    }

    /// Mounts body inside a non-scrolling `flex_1().min_h(0)` host (for split/resizable panes).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn fixed_body(mut self) -> Self {
        self.fixed_body = true;
        self
    }

    /// Sets an optional header bar above the body.
    pub fn header(mut self, build: impl Fn() -> AnyElement + 'static) -> Self {
        self.header = Some(Rc::new(build));
        self
    }

    /// Sets an optional footer bar below the body.
    pub fn footer(mut self, build: impl Fn() -> AnyElement + 'static) -> Self {
        self.footer = Some(Rc::new(build));
        self
    }

    /// Renders the configured modal overlay tree.
    pub fn render(self, build_body: impl Fn() -> AnyElement + 'static) -> impl IntoElement {
        let bounds = self.bounds;
        let fixed_body = self.fixed_body;
        let header = self.header;
        let footer = self.footer;
        let body_fn: SlotBuilder = Rc::new(build_body);
        ui_modal_shell(
            self.open,
            self.escape_when,
            self.label,
            self.on_close,
            None,
            move || build_modal_card(bounds, fixed_body, &header, &footer, &body_fn),
        )
    }
}

fn build_modal_card(
    bounds: ModalBounds,
    fixed_body: bool,
    header: &Option<SlotBuilder>,
    footer: &Option<SlotBuilder>,
    build_body: &SlotBuilder,
) -> View {
    let mut card = ui_modal_card().w(move || px(bounds.resolve_width(window().width.0)));
    card = if fixed_body {
        card.h(move || px(bounds.resolve_height(window().height.0)))
    } else {
        card.max_h(move || px(bounds.resolve_height(window().height.0)))
    };
    if let Some(h) = header {
        card = card.child(h());
    }
    let body = build_body();
    card = if fixed_body {
        card.child(view().flex_1().min_h(px(0.0)).w_full().child(body))
    } else {
        let chrome_reserve =
            header.as_ref().map_or(0.0, |_| 48.0) + footer.as_ref().map_or(0.0, |_| 48.0);
        card.child(
            scroll()
                .w_full()
                .max_h(move || {
                    px((bounds.resolve_height(window().height.0) - chrome_reserve).max(160.0))
                })
                .child(body),
        )
    };
    if let Some(f) = footer {
        card = card.child(f());
    }
    card
}

/// Standard modal header bar with title, optional badge/extra slot, and close icon button.
pub fn ui_modal_header(
    title: impl IntoReactive<SharedString>,
    extra: Option<AnyElement>,
    on_close: impl Fn() + 'static,
) -> View {
    let mut left = view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(apply_type_role(text(title), TypeRole::Title).text_color(fg_primary()));
    if let Some(el) = extra {
        left = left.child(el);
    }
    view()
        .w_full()
        .px_4()
        .py_3()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(left)
        .child(ui_modal_close_button(on_close))
}

/// Compact modal header bar with leading accent icon, title, optional right action, and close button.
pub fn ui_modal_icon_header(
    icon: Glyph,
    title: impl IntoReactive<SharedString>,
    trailing: Option<AnyElement>,
    on_close: impl Fn() + 'static,
) -> View {
    let mut row = view()
        .w_full()
        .px_4()
        .py_2p5()
        .flex_row()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .child(glyph_px(14.0, move || icon, || color(accent_blue_text())))
        .child(
            apply_type_role(text(title), TypeRole::Title)
                .flex_1()
                .text_color(fg_primary()),
        );
    if let Some(extra) = trailing {
        row = row.child(extra);
    }
    row.child(ui_modal_close_button(on_close))
}

/// Standard modal footer bar with optional leading hint and trailing actions.
pub fn ui_modal_footer(leading: Option<AnyElement>, trailing: impl IntoElement) -> View {
    let row = view()
        .w_full()
        .px_4()
        .py_2p5()
        .flex_row()
        .items_center()
        .gap_2()
        .border_t_1()
        .border_t_color(border_subtle());
    match leading {
        Some(left) => row.justify_between().child(left).child(trailing),
        None => row.justify_end().child(trailing),
    }
}

/// Standard accented dismiss/close button shared across modal footers.
pub fn ui_modal_close_action(
    close_zh: &'static str,
    close_en: &'static str,
    on_close: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    ui_button(ButtonVariant::Secondary, ControlSize::Sm)
        .px_3p5()
        .border_color(accent_blue_border())
        .bg(accent_blue_soft())
        .hover(|s| s.bg(accent_blue_soft_hover()))
        .accessibility_label(tr_opt(close_zh, close_en))
        .on_press(on_close)
        .child(control_text(tr(close_zh, close_en)).text_color(accent_blue_text()))
}

/// Standard modal close/done footer pairing an optional muted hint with an accented dismiss button.
pub fn ui_modal_close_footer(
    hint: Option<(&'static str, &'static str)>,
    close_zh: &'static str,
    close_en: &'static str,
    on_close: impl Fn() + 'static,
) -> View {
    let leading = hint.map(|(zh, en)| {
        text(tr(zh, en))
            .text_size(move || scaled_px(TEXT_XS))
            .text_color(fg_muted())
            .into_element()
    });
    ui_modal_footer(leading, ui_modal_close_action(close_zh, close_en, on_close))
}
