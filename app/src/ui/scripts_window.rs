//! Dedicated `Scripts` window: native resizable desktop window (`1040x700`), responsive modal on `wasm32`.

#[allow(unused_imports)]
use super::*;

use nsh_base::{h_resizable, resizable_panel};

#[derive(Clone)]
pub(crate) struct ScriptsWindowProps {
    pub(crate) profiles: ProfileSignals,
    pub(crate) state: ScriptsUiState,
    pub(crate) controls: Arc<Controls>,
    pub(crate) filter: Signal<String>,
    pub(crate) selected: Signal<Option<u64>>,
}

fn scripts_split_layout(props: ScriptsWindowProps) -> impl IntoElement {
    let editor_ctx = ScriptsEditorCtx {
        state: props.state,
        controls: props.controls.clone(),
        filter: props.filter,
        selected_flow: props.selected,
        narrow_web: false,
    };
    view().w_full().h_full().child(
        h_resizable()
            .handle_class("w-px bg-border group-hover:bg-primary group-active:bg-primary")
            .child(
                resizable_panel()
                    .size(px(336.0))
                    .size_range(px(270.0)..px(480.0))
                    .fixed(true)
                    .child(scripts_list_pane(props.state, props.controls)),
            )
            .child(
                resizable_panel()
                    .min_size(px(420.0))
                    .child(scripts_editor_pane(editor_ctx)),
            ),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn scripts_window_body(props: ScriptsWindowProps) -> impl IntoElement {
    let esc_state = props.state;
    let esc_profiles = props.profiles;
    on_key_with(
        "escape",
        KeyOptions {
            when: nsh_core::keymap::When::Auto,
            ..KeyOptions::default()
        },
        move |_| close_scripts_window(esc_state, esc_profiles),
    );
    let save_state = props.state;
    let save_controls = props.controls.clone();
    on_key_with(
        "mod+s",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..KeyOptions::default()
        },
        move |_| {
            if !matches!(save_state.selected.get_untracked(), ScriptSelection::None) {
                save_draft_script(save_state, save_controls.clone());
            }
        },
    );
    view()
        .w_full()
        .h_full()
        .bg(bg_card())
        .child(scripts_split_layout(props))
}

/// Renders the dedicated `Scripts` window as a native desktop child window (`id = "scripts"`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn scripts_window(props: ScriptsWindowProps) -> impl IntoElement {
    let open = props.profiles.scripts_open;
    let state = props.state;
    let load_controls = props.controls.clone();
    let was_open = stored(false);
    effect(move || {
        let is_open = open.get();
        if is_open && !was_open.get() {
            refresh_scripts_state(state, &load_controls);
        }
        was_open.replace(is_open);
    });
    let close_state = props.state;
    let close_profiles = props.profiles;
    nsh_core::element::desktop::window()
        .id("scripts")
        .kind(nsh_core::desktop::WindowKind::Normal)
        .parent("main")
        .default_size(Size::new(px(1040.0), px(700.0)))
        .restore_bounds(true)
        .title(tr("脚本 — zniff", "Scripts — zniff"))
        .open(move || open.get())
        .on_open_change(move |ev| {
            if !ev.open {
                close_scripts_window(close_state, close_profiles);
            }
        })
        .content(move || scripts_window_body(props.clone()))
}

#[cfg(target_arch = "wasm32")]
fn scripts_modal_header(state: ScriptsUiState, profiles: ProfileSignals) -> impl IntoElement {
    view()
        .w_full()
        .px_4()
        .py_2p5()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_b_color(border_subtle())
        .bg(bg_chrome())
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(glyph_px(14.0, || Glyph::Code, || color(accent_blue_text())))
                .child(
                    text(tr("脚本", "Scripts"))
                        .text_size(px(TEXT_LG))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg_primary()),
                ),
        )
        .child(ui_modal_close_button(move || {
            close_scripts_window(state, profiles);
        }))
}

#[cfg(target_arch = "wasm32")]
fn scripts_modal_content(props: ScriptsWindowProps) -> impl IntoElement {
    let narrow = move || window().width.0 < 760.0;
    let split_props = props.clone();
    let list_state = props.state;
    let list_controls = props.controls.clone();
    let editor_ctx = ScriptsEditorCtx {
        state: props.state,
        controls: props.controls,
        filter: props.filter,
        selected_flow: props.selected,
        narrow_web: true,
    };
    when(narrow, move || {
        when(move || list_state.web_pane_editor.get(), {
            let ctx = editor_ctx.clone();
            move || scripts_editor_pane(ctx.clone())
        })
        .otherwise({
            let controls = list_controls.clone();
            move || scripts_list_pane(list_state, controls.clone())
        })
    })
    .otherwise(move || scripts_split_layout(split_props.clone()))
}

/// Renders the `Scripts` workspace as a responsive ~92% viewport modal on `wasm32`.
#[cfg(target_arch = "wasm32")]
pub(crate) fn scripts_window(props: ScriptsWindowProps) -> impl IntoElement {
    let open = props.profiles.scripts_open;
    let esc_state = props.state;
    let esc_profiles = props.profiles;
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Auto,
        move || close_scripts_window(esc_state, esc_profiles),
    );
    let save_state = props.state;
    let save_controls = props.controls.clone();
    let save_open = open;
    on_key_with(
        "mod+s",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..KeyOptions::default()
        },
        move |_| {
            if save_open.get_untracked()
                && !matches!(save_state.selected.get_untracked(), ScriptSelection::None)
            {
                save_draft_script(save_state, save_controls.clone());
            }
        },
    );
    let dismiss = popover_dismiss_context();
    let load_state = props.state;
    let load_controls = props.controls.clone();
    let was_open = stored(false);
    effect(move || {
        let is_open = open.get();
        if is_open && let Some(d) = dismiss {
            d.dismiss();
        }
        if is_open && !was_open.get() {
            refresh_scripts_state(load_state, &load_controls);
        }
        was_open.replace(is_open);
    });
    when(
        move || open.get(),
        move || {
            let body_props = props.clone();
            let state = props.state;
            let profiles = props.profiles;
            let backdrop = ui_modal_backdrop(move || close_scripts_window(state, profiles));
            let card = ui_modal_card()
                .w(move || px((window().width.0 * 0.92).clamp(320.0, 1180.0)))
                .h(move || px((window().height.0 * 0.90).clamp(360.0, 780.0)))
                .child(scripts_modal_header(state, profiles))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(scripts_modal_content(body_props)),
                );
            dialog()
                .animation(nsh_core::ModalAnimation::None)
                .close_on_escape(false)
                .optional_label(tr_opt("脚本", "Scripts"))
                .on_cancel(move || close_scripts_window(state, profiles))
                .child(
                    overlay()
                        .inset_0()
                        .on_cancel(move || close_scripts_window(state, profiles))
                        .child(
                            view()
                                .w_full()
                                .h_full()
                                .items_center()
                                .justify_center()
                                .child(backdrop)
                                .child(card),
                        ),
                )
        },
    )
}
