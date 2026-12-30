use std::collections::HashMap;

use nsh_base::button;
use nsh_core::prelude::*;
use nsh_core::{
    ApproxTextEngine, Core, EventKind, EventPayload, InputConfig, MountItem, NodeId, PressEvent,
    ROOT_ID, platform::Os,
};

use crate::appearance::scaled_px;
use crate::prelude::*;
use crate::test_harness::{
    HeadlessTree, desktop_env, init_core, ios_phone_env, mount_env, provide_base_contexts,
};
use crate::theme::{
    accent_blue, bg_canvas, bg_card, build_nsh_theme, build_nsh_theme_with_fonts, danger_button_bg,
    fg_on_accent, fg_primary, focus_ring,
};
use zniff_core::i18n::Lang;

fn node_id_by_label(tree: &HeadlessTree, label: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .find(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
        .unwrap_or_else(|| panic!("missing node with label {label:?}"))
}

fn node_id_by_text_parent(tree: &HeadlessTree, exact: &str) -> NodeId {
    let tid = tree
        .live_node_ids()
        .into_iter()
        .find(|id| tree.texts.get(id).is_some_and(|s| s == exact))
        .unwrap_or_else(|| panic!("missing text {exact:?}"));
    tree.parent[&tid]
}

fn density_harness_buttons(count: Signal<u32>, toggle_on: Signal<bool>) -> View {
    view()
        .flex_col()
        .items_start()
        .gap_1()
        .child(
            ui_button(ButtonVariant::Primary, ControlSize::Xs)
                .accessibility_label(Some(SharedString::from("btn_xs")))
                .on_press(move || count.update(|n| *n += 1))
                .child(text("×")),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .accessibility_label(Some(SharedString::from("btn_sm")))
                .on_press(move || {})
                .child(text("Save")),
        )
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Md)
                .accessibility_label(Some(SharedString::from("btn_md")))
                .on_press(move || {})
                .child(text("Apply")),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .px(px(6.0))
                .accessibility_label(Some(SharedString::from("btn_static_px")))
                .on_press(move || {})
                .child(text("Save")),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Sm)
                .h(move || scaled_px(24.0))
                .accessibility_label(Some(SharedString::from("btn_override_h")))
                .on_press(move || {})
                .child(text("CustomH")),
        )
        .child(
            ui_icon_button(ButtonVariant::Ghost, ControlSize::Xs)
                .accessibility_label(Some(SharedString::from("icon_xs")))
                .on_press(move || {})
                .child(text("i")),
        )
        .child(
            ui_toggle_button(ControlSize::Sm, move || toggle_on.get())
                .accessibility_label(Some(SharedString::from("toggle_sm")))
                .on_press(move || toggle_on.update(|v| *v = !*v))
                .child(text("Toggle")),
        )
}

fn density_harness_inputs(input_val: Signal<String>, trigger_open: Signal<bool>) -> View {
    view()
        .flex_col()
        .items_start()
        .gap_1()
        .child(ui_text_input(input_val, "input_sm", "Type", move |v| {
            input_val.set(v.to_string())
        }))
        .child(
            ui_control_trigger(move || trigger_open.get())
                .label("trigger_sm")
                .on_press(move || trigger_open.update(|v| *v = !*v))
                .child(text("Pick")),
        )
        .child(ui_chip_button(
            ControlSize::Xs,
            || false,
            "Chip",
            move || {},
        ))
        .child(ui_radio_pill("Opt", || true, move || {}))
        .child(
            ui_row_button(|| false, move || {})
                .accessibility_label(Some(SharedString::from("row_btn")))
                .child(text("Row")),
        )
        .child(ui_text_input_sized(
            input_val,
            "input_sized",
            "Sized",
            24.0,
            false,
            move |_| {},
        ))
        .child(ui_modal_close_button(move || {}))
        .child(ui_switch_row("Notifications", || true, move |_| {}))
}

#[component]
fn DensityHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let density_sig = provide_density(None);
    let count = signal(0_u32);
    let toggle_on = signal(false);
    let input_val = signal(String::new());
    let trigger_open = signal(false);
    view()
        .w(px(640.0))
        .h(px(640.0))
        .flex_col()
        .items_start()
        .gap_2()
        .child(density_harness_buttons(count, toggle_on))
        .child(density_harness_inputs(input_val, trigger_open))
        .child(
            button()
                .on_press(move |_: &()| {
                    density_sig.set(Some(match current_density() {
                        Density::Compact => Density::Touch,
                        Density::Touch => Density::Compact,
                    }));
                })
                .child(text("FLIP_DENSITY")),
        )
        .child(text(move || {
            format!("DENSITY|{:?}|{}", current_density(), count.get())
        }))
}

fn assert_compact_metrics(tree: &HeadlessTree) {
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_xs"))
            .size
            .height
            .0,
        22.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_sm"))
            .size
            .height
            .0,
        28.0
    );
    let w_default_px = tree
        .abs_frame(node_id_by_label(tree, "btn_sm"))
        .size
        .width
        .0;
    let w_static_px = tree
        .abs_frame(node_id_by_label(tree, "btn_static_px"))
        .size
        .width
        .0;
    assert!(
        (w_default_px - w_static_px - 8.0).abs() < 0.5,
        "Compact static .px(6.0) override must not be shadowed (default={w_default_px}, custom={w_static_px})"
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_md"))
            .size
            .height
            .0,
        32.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_override_h"))
            .size
            .height
            .0,
        24.0
    );
    let icon_compact = tree.abs_frame(node_id_by_label(tree, "icon_xs")).size;
    assert_eq!((icon_compact.width.0, icon_compact.height.0), (22.0, 22.0));
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "toggle_sm"))
            .size
            .height
            .0,
        28.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "input_sm"))
            .size
            .height
            .0,
        28.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "trigger_sm"))
            .size
            .height
            .0,
        28.0
    );
    let sw_id = node_id_by_text_parent(tree, "Notifications");
    let track_size = tree.abs_frame(tree.children[&sw_id][0]).size;
    assert_eq!((track_size.width.0, track_size.height.0), (28.0, 16.0));
}

fn assert_touch_targets(tree: &HeadlessTree) {
    for label in ["icon_xs", "Close"] {
        let effective = tree.effective_touch_size(node_id_by_label(tree, label));
        assert!(
            effective.height.0 >= TOUCH_TARGET_MIN_PT && effective.width.0 >= TOUCH_TARGET_MIN_PT,
            "icon touch target {label} must have >= 44x44pt effective hitbox, got {effective:?}"
        );
    }
    for label in ["btn_xs", "btn_sm", "btn_md", "toggle_sm", "trigger_sm"] {
        let id = node_id_by_label(tree, label);
        let drawn = tree.abs_frame(id).size;
        let effective = tree.effective_touch_size(id);
        assert!(
            drawn.height.0 >= 28.0 && effective.height.0 >= TOUCH_TARGET_MIN_PT,
            "touch target {label} must draw >= 28pt and hit >= 44pt, got drawn={drawn:?} effective={effective:?}"
        );
    }
    for label in ["input_sm", "row_btn", "input_sized"] {
        assert!(tree.abs_frame(node_id_by_label(tree, label)).size.height.0 >= TOUCH_TARGET_MIN_PT);
    }
    assert!(
        tree.effective_touch_size(node_id_by_text_parent(tree, "Chip"))
            .height
            .0
            >= TOUCH_TARGET_MIN_PT
    );
    assert!(
        tree.effective_touch_size(node_id_by_text_parent(tree, "Opt"))
            .height
            .0
            >= TOUCH_TARGET_MIN_PT
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_xs"))
            .size
            .height
            .0,
        28.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_sm"))
            .size
            .height
            .0,
        34.0
    );
    assert_eq!(
        tree.abs_frame(node_id_by_label(tree, "btn_md"))
            .size
            .height
            .0,
        44.0
    );
    let sw_id = node_id_by_text_parent(tree, "Notifications");
    assert!(tree.abs_frame(sw_id).size.height.0 >= TOUCH_TARGET_MIN_PT);
    let track_size = tree.abs_frame(tree.children[&sw_id][0]).size;
    assert_eq!((track_size.width.0, track_size.height.0), (51.0, 31.0));
}

#[test]
fn switch_metrics_follow_density() {
    let compact = switch_metrics(Density::Compact);
    assert_eq!(
        (
            compact.track_w,
            compact.track_h,
            compact.thumb,
            compact.travel
        ),
        (28.0, 16.0, 12.0, 12.0)
    );

    let touch = switch_metrics(Density::Touch);
    assert_eq!(
        (touch.track_w, touch.track_h, touch.thumb, touch.travel),
        (51.0, 31.0, 27.0, 20.0)
    );

    for m in [compact, touch] {
        assert_eq!(m.pad * 2.0 + m.thumb, m.track_h);
        assert_eq!(m.travel, m.track_w - m.thumb - m.pad * 2.0);
    }
}

#[test]
fn scale_tokens_are_strictly_ordered() {
    const {
        assert!(TEXT_XS < TEXT_SM);
        assert!(TEXT_SM < TEXT_MD);
        assert!(TEXT_MD < TEXT_LG);
        assert!(RADIUS_SM < RADIUS_MD);
        assert!(RADIUS_MD < RADIUS_LG);
        assert!(RADIUS_LG < RADIUS_XL);
        assert!(TRACKING_TITLE < TRACKING_HEADING && TRACKING_HEADING < 0.0);
        assert!(TRACKING_CAPTION > 0.0);
        assert!(MOTION_PRESS_MS < MOTION_EXIT_MS);
        assert!(MOTION_EXIT_MS < MOTION_INSTANT_MS);
        assert!(MOTION_INSTANT_MS < MOTION_FAST_MS);
        assert!(MOTION_FAST_MS < MOTION_BASE_MS);
        assert!(MOTION_BASE_MS < MOTION_PULSE_MS);
        assert!(PRESS_SCALE_ICON > 0.85 && PRESS_SCALE_ICON < PRESS_SCALE);
        assert!(PRESS_SCALE < 1.0);
    }

    let sizes = [ControlSize::Xs, ControlSize::Sm, ControlSize::Md];
    for density in [Density::Compact, Density::Touch] {
        for pair in sizes.windows(2) {
            let [smaller, larger] = [pair[0], pair[1]];
            assert!(smaller.height_for(density) < larger.height_for(density));
            assert!(smaller.icon_size_for(density) < larger.icon_size_for(density));
            assert!(smaller.padding_x_for(density) < larger.padding_x_for(density));
            assert!(smaller.text_size_for(density) <= larger.text_size_for(density));
            assert!(smaller.radius_for(density) <= larger.radius_for(density));
            assert!(smaller.gap_for(density) <= larger.gap_for(density));
        }
    }
}

#[test]
fn density_tokens_preserve_compact_and_enforce_touch_minimums() {
    assert_eq!(Density::default(), Density::Compact);
    assert!(Density::Compact.is_compact());
    assert!(!Density::Compact.is_touch());
    assert!(Density::Touch.is_touch());
    assert_eq!(Density::Compact.min_target_pt(), 0.0);
    assert_eq!(Density::Touch.min_target_pt(), TOUCH_TARGET_MIN_PT);

    assert_eq!(ControlSize::Xs.height(), 22.0);
    assert_eq!(ControlSize::Sm.height(), 28.0);
    assert_eq!(ControlSize::Md.height(), 32.0);
    assert_eq!(ControlSize::Xs.padding_x(), 8.0);
    assert_eq!(ControlSize::Sm.padding_x(), 10.0);
    assert_eq!(ControlSize::Md.padding_x(), 12.0);
    assert_eq!(ControlSize::Xs.text_size(), TEXT_XS);
    assert_eq!(ControlSize::Sm.text_size(), TEXT_SM);
    assert_eq!(ControlSize::Md.text_size(), TEXT_SM);
    assert_eq!(ControlSize::Xs.icon_size(), 12.0);
    assert_eq!(ControlSize::Sm.icon_size(), 14.0);
    assert_eq!(ControlSize::Md.icon_size(), 16.0);
    assert_eq!(ControlSize::Xs.radius(), RADIUS_SM);
    assert_eq!(ControlSize::Sm.radius(), RADIUS_MD);
    assert_eq!(ControlSize::Md.radius(), RADIUS_MD);
    assert_eq!(ControlSize::Xs.gap(), 4.0);
    assert_eq!(ControlSize::Sm.gap(), 4.0);
    assert_eq!(ControlSize::Md.gap(), 6.0);

    // Compact ControlSize height snapshot (must never regress).
    assert_eq!(
        [
            ControlSize::Xs.height_for(Density::Compact),
            ControlSize::Sm.height_for(Density::Compact),
            ControlSize::Md.height_for(Density::Compact),
        ],
        [22.0, 28.0, 32.0]
    );

    assert_eq!(
        [
            ControlSize::Xs.height_for(Density::Touch),
            ControlSize::Sm.height_for(Density::Touch),
            ControlSize::Md.height_for(Density::Touch),
        ],
        [28.0, 34.0, 44.0]
    );

    for size in [ControlSize::Xs, ControlSize::Sm, ControlSize::Md] {
        let drawn = control_height_for(size, Density::Touch).0;
        let slop = touch_hit_slop_for(Density::Touch, drawn, None);
        assert!(drawn + slop.top.0 + slop.bottom.0 >= TOUCH_TARGET_MIN_PT);
        assert!(size.padding_x_for(Density::Touch) > size.padding_x());
        assert!(size.icon_size_for(Density::Touch) > size.icon_size());
        assert!(size.text_size_for(Density::Touch) > size.text_size());
    }
}

#[test]
fn scoped_density_overrides_restore_on_exit_and_panic() {
    set_density_override(None);
    assert_eq!(current_density(), Density::Compact);

    with_density(Density::Touch, || {
        assert_eq!(current_density(), Density::Touch);
        with_density(Density::Compact, || {
            assert_eq!(current_density(), Density::Compact);
        });
        assert_eq!(current_density(), Density::Touch);
    });
    assert_eq!(current_density(), Density::Compact);

    let panicked = std::panic::catch_unwind(|| {
        with_density(Density::Touch, || {
            assert_eq!(current_density(), Density::Touch);
            panic!("simulated panic inside scoped density");
        });
    });
    assert!(panicked.is_err());
    assert_eq!(current_density(), Density::Compact);
}

#[test]
fn headless_density_adapts_compact_vs_touch_and_preserves_bound_style() {
    let size = Size::new(px(640.0), px(640.0));
    let mut env = desktop_env(size);
    let (mut core, mut tree) = mount_env::<DensityHarness>(size, Some(env));
    assert!(tree.has_text("DENSITY|Compact|0"));
    assert_compact_metrics(&tree);

    // Switching platform environment to mobile (iOS Phone) transitions reactively to Touch >= 44pt.
    env.os = nsh_core::platform::Os::Ios;
    env.idiom = nsh_core::platform::Idiom::Phone;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.has_text("DENSITY|Touch|0"));
    assert_touch_targets(&tree);
    assert!(tree.press_label(&mut core, "btn_xs"));
    assert!(tree.has_text("DENSITY|Touch|1"));

    // font_scale < 1.0 keeps >= 44pt effective hitbox; font_scale > 1.0 scales up comfortably.
    env.font_scale = 0.8;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(
        tree.effective_touch_size(node_id_by_label(&tree, "icon_xs"))
            .height
            .0
            >= TOUCH_TARGET_MIN_PT
    );
    env.font_scale = 1.4;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(
        tree.abs_frame(node_id_by_label(&tree, "btn_sm"))
            .size
            .height
            .0
            > 34.0
    );

    // Context signal override (`provide_density`) flips Touch <-> Compact reactively.
    env.font_scale = 1.0;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.press_text(&mut core, "FLIP_DENSITY"));
    assert!(tree.has_text("DENSITY|Compact|1"));
    assert_eq!(
        tree.abs_frame(node_id_by_label(&tree, "btn_sm"))
            .size
            .height
            .0,
        28.0
    );
    assert!(tree.press_text(&mut core, "FLIP_DENSITY"));
    assert!(tree.has_text("DENSITY|Touch|1"));
    assert_eq!(
        tree.abs_frame(node_id_by_label(&tree, "btn_sm"))
            .size
            .height
            .0,
        34.0
    );
}

#[test]
fn headless_density_maps_android_and_web_idioms() {
    let size = Size::new(px(640.0), px(640.0));
    let mut env = desktop_env(size);
    let (mut core, mut tree) = mount_env::<DensityHarness>(size, Some(env));
    assert!(tree.has_text("DENSITY|Compact|0"));

    env.os = nsh_core::platform::Os::Android;
    env.idiom = nsh_core::platform::Idiom::Phone;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.has_text("DENSITY|Touch|0"));

    env.os = nsh_core::platform::Os::Web;
    env.idiom = nsh_core::platform::Idiom::Desktop;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.has_text("DENSITY|Compact|0"));

    env.idiom = nsh_core::platform::Idiom::Phone;
    core.set_environment(env);
    tree.pump(&mut core);
    assert!(tree.has_text("DENSITY|Touch|0"));
}

#[test]
fn build_nsh_theme_syncs_semantic_tokens_and_mono_font() {
    let base_theme = build_nsh_theme(None);
    assert_eq!(base_theme.background, bg_canvas());
    assert_eq!(base_theme.foreground, fg_primary());
    assert_eq!(base_theme.card, bg_card());
    assert_eq!(base_theme.primary, accent_blue());
    assert_eq!(base_theme.primary_foreground, fg_on_accent());
    assert_eq!(base_theme.destructive, danger_button_bg());
    assert_eq!(base_theme.ring, focus_ring());
    assert_eq!(base_theme.radius, px(RADIUS_MD));
    assert_eq!(base_theme.font_mono, None);

    let mono_theme = build_nsh_theme(Some("Menlo"));
    assert_eq!(mono_theme.font_sans, None);
    assert_eq!(mono_theme.font_mono.as_deref(), Some("Menlo"));
    assert_eq!(mono_theme.radius, px(RADIUS_MD));

    let both_theme = build_nsh_theme_with_fonts(Some("Inter"), Some("Fira Code"));
    assert_eq!(both_theme.font_sans.as_deref(), Some("Inter"));
    assert_eq!(both_theme.font_mono.as_deref(), Some("Fira Code"));
}

#[test]
fn ui_weight_medium_matches_platform_native_medium() {
    #[cfg(target_os = "macos")]
    assert_eq!(UI_WEIGHT_MEDIUM, nsh_core::prelude::FontWeight(510));
    #[cfg(not(target_os = "macos"))]
    assert_eq!(UI_WEIGHT_MEDIUM, nsh_core::prelude::FontWeight::MEDIUM);
    assert_eq!(TypeRole::Label.weight(), UI_WEIGHT_MEDIUM);
    assert_eq!(TypeRole::Caption.weight(), UI_WEIGHT_MEDIUM);
}

#[derive(Default)]
struct InputProbeTree {
    parent: HashMap<NodeId, NodeId>,
    children: HashMap<NodeId, Vec<NodeId>>,
    frames: HashMap<NodeId, Bounds<Points>>,
    texts: HashMap<NodeId, String>,
    labels: HashMap<NodeId, Option<String>>,
    roles: HashMap<NodeId, AccessibilityRole>,
    configs: HashMap<NodeId, Box<InputConfig>>,
}

impl InputProbeTree {
    fn apply_item(&mut self, item: &MountItem) {
        match item {
            MountItem::Insert {
                parent,
                child,
                before,
            } => {
                if let Some(old) = self.parent.insert(*child, *parent)
                    && let Some(list) = self.children.get_mut(&old)
                {
                    list.retain(|c| c != child);
                }
                let list = self.children.entry(*parent).or_default();
                list.retain(|c| c != child);
                match before.and_then(|b| list.iter().position(|c| *c == b)) {
                    Some(pos) => list.insert(pos, *child),
                    None => list.push(*child),
                }
            }
            MountItem::Remove { id } => {
                if let Some(old) = self.parent.remove(id)
                    && let Some(list) = self.children.get_mut(&old)
                {
                    list.retain(|c| c != id);
                }
            }
            MountItem::Delete { id } => {
                if let Some(old) = self.parent.remove(id)
                    && let Some(list) = self.children.get_mut(&old)
                {
                    list.retain(|c| c != id);
                }
                self.children.remove(id);
                self.frames.remove(id);
                self.texts.remove(id);
                self.labels.remove(id);
                self.roles.remove(id);
                self.configs.remove(id);
            }
            MountItem::Frame { id, frame } => {
                self.frames.insert(*id, *frame);
            }
            MountItem::Text { id, text, .. } => {
                self.texts.insert(*id, text.text.clone());
            }
            MountItem::Input { id, config } => {
                self.configs.insert(*id, config.clone());
            }
            MountItem::ViewProps { id, props } => {
                self.roles.insert(*id, props.accessibility.role);
                self.labels.insert(
                    *id,
                    props.accessibility.label.as_deref().map(str::to_string),
                );
            }
            _ => {}
        }
    }

    fn pump(&mut self, core: &mut Core<ApproxTextEngine>) -> bool {
        let mut any_commit = false;
        let mut evs = Vec::new();
        for _ in 0..16 {
            let batch = core.commit();
            if let Some(b) = &batch {
                any_commit = true;
                for item in &b.items {
                    self.apply_item(item);
                }
            }
            evs.clear();
            core.take_events(&mut evs);
            let mut any = false;
            for ev in evs.drain(..) {
                if let nsh_core::element::JsEvent::Event(id, kind, payload) = ev {
                    any |= core.component_event(id, kind, &payload);
                }
            }
            if batch.is_none() && !any {
                break;
            }
        }
        any_commit
    }

    fn live_node_ids(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![ROOT_ID];
        while let Some(id) = stack.pop() {
            out.push(id);
            if let Some(kids) = self.children.get(&id) {
                for &child in kids.iter().rev() {
                    stack.push(child);
                }
            }
        }
        out
    }

    fn input_by_label(&self, label: &str) -> (NodeId, &InputConfig) {
        let id = self
            .live_node_ids()
            .into_iter()
            .find(|id| self.labels.get(id).and_then(|l| l.as_deref()) == Some(label))
            .unwrap_or_else(|| panic!("missing input with label {label:?}"));
        let cfg = self
            .configs
            .get(&id)
            .unwrap_or_else(|| panic!("missing InputConfig for {label:?}"));
        (id, cfg)
    }

    fn press_text(&mut self, core: &mut Core<ApproxTextEngine>, exact: &str) -> bool {
        let Some(text_id) = self
            .live_node_ids()
            .into_iter()
            .find(|id| self.texts.get(id).is_some_and(|s| s == exact))
        else {
            return false;
        };
        let Some(mut cur) = self.parent.get(&text_id).copied() else {
            return false;
        };
        for _ in 0..3 {
            core.component_event(
                cur,
                EventKind::Press,
                &EventPayload::Press(PressEvent::default()),
            );
            if self.pump(core) {
                return true;
            }
            let Some(&next) = self.parent.get(&cur) else {
                break;
            };
            cur = next;
        }
        true
    }
}

fn technical_default_inputs_group(val: Signal<String>) -> View {
    view()
        .w_full()
        .flex_col()
        .gap_1()
        .child(ui_input_a11y(input(), "raw_input").placeholder("Raw prose"))
        .child(ui_text_input(
            val,
            "tech_text",
            "api.vicanso.dev",
            move |_| {},
        ))
        .child(ui_cell_text_input(
            val,
            "tech_cell",
            "*.vicanso.dev",
            move |_| {},
        ))
        .child(ui_text_input_sized(
            val,
            "tech_sized_single",
            "edge.vicanso.dev",
            24.0,
            false,
            move |_| {},
        ))
        .child(ui_text_input_sized(
            val,
            "tech_sized_multi",
            "https://api.vicanso.dev/v1",
            72.0,
            true,
            move |_| {},
        ))
        .child(ui_cell_text_input_sized(
            val,
            "tech_cell_sized",
            "auth.vicanso.dev",
            64.0,
            true,
            move |_| {},
        ))
        .child(ui_validated_input(
            val,
            "tech_validated",
            "relay.vicanso.dev",
            || false,
            || false,
            move |_| {},
        ))
        .child(ui_validated_input(
            val,
            "tech_validated_masked",
            "token",
            || true,
            || true,
            move |_| {},
        ))
}

#[component]
fn TechnicalInputsHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let val = signal(String::new());
    let override_on = signal(false);

    view()
        .w(px(480.0))
        .h(px(640.0))
        .flex_col()
        .gap_2()
        .child(technical_default_inputs_group(val))
        .child(
            ui_text_input(val, "static_override", "Notes", move |_| {})
                .spell_check(true)
                .auto_correct(true)
                .auto_capitalize(AutoCapitalize::Words),
        )
        .child(
            ui_cell_text_input(val, "reactive_override", "Body", move |_| {})
                .spell_check(move || override_on.get())
                .auto_correct(move || override_on.get())
                .auto_capitalize(move || {
                    if override_on.get() {
                        AutoCapitalize::Sentences
                    } else {
                        AutoCapitalize::None
                    }
                }),
        )
        .child(
            button()
                .on_press(move |_: &()| override_on.update(|on| *on = !*on))
                .child(text("TOGGLE_INPUT_OVERRIDE")),
        )
}

fn assert_technical_defaults(tree: &InputProbeTree, label: &str) {
    let (id, cfg) = tree.input_by_label(label);
    assert_eq!(
        cfg.auto_capitalize,
        AutoCapitalize::None,
        "{label} must disable auto_capitalize"
    );
    assert!(!cfg.auto_correct, "{label} must disable auto_correct");
    assert_eq!(
        cfg.spell_check,
        Some(false),
        "{label} must set spell_check(false)"
    );
    for os in [Os::MacOs, Os::Ios, Os::Android, Os::Windows, Os::Web] {
        assert!(
            !cfg.checks_spelling(os),
            "{label} must disable checks_spelling on {os:?}"
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(tree.roles.get(&id), Some(&AccessibilityRole::Textbox));
}

#[test]
fn headless_technical_inputs_disable_spellcheck_autocorrect_and_allow_overrides() {
    let size = Size::new(px(480.0), px(640.0));
    let mut core = init_core::<TechnicalInputsHarness>(size);
    core.set_environment(desktop_env(size));
    let mut tree = InputProbeTree::default();
    tree.pump(&mut core);

    // Baseline raw input() retains NSH prose defaults so the assertions below prove active kit override.
    let (_, raw_cfg) = tree.input_by_label("raw_input");
    assert_eq!(raw_cfg.auto_capitalize, AutoCapitalize::Sentences);
    assert!(raw_cfg.auto_correct);
    assert_eq!(raw_cfg.spell_check, None);
    assert!(raw_cfg.checks_spelling(Os::Ios));

    for label in [
        "tech_text",
        "tech_cell",
        "tech_sized_single",
        "tech_sized_multi",
        "tech_cell_sized",
        "tech_validated",
        "tech_validated_masked",
    ] {
        assert_technical_defaults(&tree, label);
    }

    let (text_id, text_cfg) = tree.input_by_label("tech_text");
    assert_eq!(text_cfg.placeholder, "api.vicanso.dev");
    assert_eq!(tree.frames[&text_id].size.height.0, 28.0);
    assert!(!tree.input_by_label("tech_sized_single").1.multiline);
    assert!(tree.input_by_label("tech_sized_multi").1.multiline);
    assert!(tree.input_by_label("tech_cell_sized").1.multiline);
    assert!(!tree.input_by_label("tech_validated").1.secure);
    assert!(tree.input_by_label("tech_validated_masked").1.secure);

    // Explicit static overrides work without being shadowed by kit defaults.
    let (_, static_cfg) = tree.input_by_label("static_override");
    assert_eq!(static_cfg.spell_check, Some(true));
    assert!(static_cfg.auto_correct);
    assert_eq!(static_cfg.auto_capitalize, AutoCapitalize::Words);
    assert!(static_cfg.checks_spelling(Os::MacOs));
    assert!(static_cfg.checks_spelling(Os::Ios));

    // Explicit reactive overrides transition cleanly off -> on -> off via UI press.
    let (_, rx_cfg) = tree.input_by_label("reactive_override");
    assert_eq!(rx_cfg.spell_check, Some(false));
    assert!(!rx_cfg.auto_correct);
    assert_eq!(rx_cfg.auto_capitalize, AutoCapitalize::None);

    assert!(tree.press_text(&mut core, "TOGGLE_INPUT_OVERRIDE"));
    let (_, rx_cfg) = tree.input_by_label("reactive_override");
    assert_eq!(rx_cfg.spell_check, Some(true));
    assert!(rx_cfg.auto_correct);
    assert_eq!(rx_cfg.auto_capitalize, AutoCapitalize::Sentences);
    assert!(rx_cfg.checks_spelling(Os::Ios));

    assert!(tree.press_text(&mut core, "TOGGLE_INPUT_OVERRIDE"));
    let (_, rx_cfg) = tree.input_by_label("reactive_override");
    assert_eq!(rx_cfg.spell_check, Some(false));
    assert!(!rx_cfg.auto_correct);
    assert_eq!(rx_cfg.auto_capitalize, AutoCapitalize::None);
    assert!(!rx_cfg.checks_spelling(Os::Ios));

    // Switching to Touch preserves technical defaults while BoundStyle adapts height >= 44pt.
    core.set_environment(ios_phone_env(size));
    tree.pump(&mut core);
    assert_technical_defaults(&tree, "tech_text");
    assert_eq!(tree.frames[&text_id].size.height.0, TOUCH_TARGET_MIN_PT);
}
