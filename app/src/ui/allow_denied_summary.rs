//! Desktop/Web `Controls` adapter around [`zniff_ui::allow_denied_summary::allow_denied_summary_view`].

#[allow(unused_imports)]
use super::*;

/// Displays the live count of `allow_hosts`-blocked requests, top denied hosts, a Reset button,
/// and (when not locked by CLI/env) a one-click `+ Allow` button per host.
pub(crate) fn allow_denied_summary_section(
    denied: Signal<allow_hosts::AllowDeniedSummary>,
    allow_hosts: Signal<String>,
    allow_hosts_locked: Signal<bool>,
    controls: Arc<Controls>,
) -> impl IntoElement {
    let reset_controls = controls.clone();
    let allow_controls = controls;
    zniff_ui::allow_denied_summary::allow_denied_summary_view(
        denied,
        allow_hosts_locked,
        move || {
            reset_controls.hub.reset_allow_denied();
            denied.set(reset_controls.hub.allow_denied_summary());
        },
        move |host| {
            let next = allow_hosts::append_allow_host(&allow_hosts.get_untracked(), &host);
            apply_allow_hosts_change(&allow_controls, allow_hosts, &next);
        },
    )
}
