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

fn scripts_editor_ctx(props: &ScriptsWindowProps, narrow_web: bool) -> ScriptsEditorCtx {
    ScriptsEditorCtx {
        state: props.state,
        controls: props.controls.clone(),
        filter: props.filter,
        selected_flow: props.selected,
        narrow_web,
    }
}

fn scripts_split_layout(props: ScriptsWindowProps) -> impl IntoElement {
    let editor_ctx = scripts_editor_ctx(&props, false);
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

fn bind_save_shortcut(state: ScriptsUiState, controls: Arc<Controls>, open: Option<Signal<bool>>) {
    on_key_with(
        "mod+s",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..KeyOptions::default()
        },
        move |_| {
            let is_open = open.is_none_or(|sig| sig.get_untracked());
            if is_open && !matches!(state.selected.get_untracked(), ScriptSelection::None) {
                save_draft_script(state, controls.clone());
            }
        },
    );
}

fn bind_open_refresh(open: Signal<bool>, state: ScriptsUiState, controls: Arc<Controls>) {
    let was_open = stored(false);
    effect(move || {
        let is_open = open.get();
        if is_open && !was_open.get() {
            untracked(|| refresh_scripts_state(state, &controls));
        }
        was_open.replace(is_open);
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn scripts_window_body(props: ScriptsWindowProps) -> impl IntoElement {
    provide_context(DesktopChildChrome);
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
    bind_save_shortcut(props.state, props.controls.clone(), None);
    view()
        .w_full()
        .h_full()
        .bg(move || {
            if cfg!(target_os = "macos") && !reduce_transparency() {
                AdaptiveColor::TRANSPARENT
            } else {
                bg_card()
            }
        })
        .child(scripts_split_layout(props))
}

/// Renders the dedicated `Scripts` window as a native desktop child window (`id = "scripts"`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn scripts_window(props: ScriptsWindowProps) -> impl IntoElement {
    let open = props.profiles.scripts_open;
    bind_open_refresh(open, props.state, props.controls.clone());
    let close_state = props.state;
    let close_profiles = props.profiles;
    nsh_core::element::desktop::window()
        .id("scripts")
        .kind(nsh_core::desktop::WindowKind::Normal)
        .parent("main")
        .default_size(Size::new(px(1040.0), px(700.0)))
        .restore_bounds(true)
        .attributes(move || macos_child_window_attrs(40.0))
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
fn scripts_modal_content(props: ScriptsWindowProps) -> impl IntoElement {
    let narrow = move || window().width.0 < 760.0;
    let split_props = props.clone();
    let list_state = props.state;
    let list_controls = props.controls.clone();
    let editor_ctx = scripts_editor_ctx(&props, true);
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
    let state = props.state;
    let profiles = props.profiles;
    bind_save_shortcut(state, props.controls.clone(), Some(open));
    bind_open_refresh(open, state, props.controls.clone());

    let close = move || close_scripts_window(state, profiles);
    ui_modal(move || open.get(), tr_opt("脚本", "Scripts"), close)
        .viewport_ratio(0.92, 0.90, 320.0, 1180.0, 360.0, 780.0)
        .escape_when(nsh_core::keymap::When::Auto)
        .fixed_body()
        .header(move || {
            ui_modal_icon_header(Glyph::Code, tr("脚本", "Scripts"), None, close).into_element()
        })
        .render(move || scripts_modal_content(props.clone()).into_element())
}
