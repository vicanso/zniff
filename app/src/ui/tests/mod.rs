use super::*;

pub(super) use std::net::Ipv4Addr;

pub(super) use super::{LanAddr, cert_url, choose_lan, is_listening_lan, usable_v4};
pub(super) use crate::i18n::Lang;
pub(super) use crate::session::Protocol;

pub(super) type HeadlessMountTree = super::tests_v05::HeadlessTree;

pub(super) fn mount_headless_component<C: nsh_core::prelude::Component + 'static>(
    size: Size<Points>,
) -> (
    nsh_core::Core<nsh_core::ApproxTextEngine>,
    HeadlessMountTree,
) {
    super::tests_v05::mount_desktop::<C>(size)
}

pub(super) fn make_test_controls(tag: &str) -> Arc<Controls> {
    super::tests_v05::make_controls_at(tag, "", 8895)
}

pub(super) fn make_test_json_shown(pane_w: f32) -> super::Shown {
    let shown = super::tests_v05::make_shown("http://127.0.0.1:18999/api/orders", Some(201), "");
    shown.method.set("POST".into());
    shown.pane_width.set(pane_w);
    shown.response_json.set(Some(super::JsonBody {
        flow_id: 2,
        body_hash: 1,
        value: Arc::new(serde_json::json!({"ok": true})),
    }));
    shown
}

mod detail_body_and_hex;
mod detail_hydration_and_json;
mod filters_and_facets;
mod lan_and_qr;
mod layout_and_onboarding;
mod list_columns;
mod list_rows_and_selection;
mod profiles_and_rules;
mod source_audits_and_scroll;
mod toolbar_and_access;
