#[allow(unused_imports)]
use super::super::*;

pub(crate) fn ui_save_pref(
    controls: &Controls,
    pref: PrefName,
    change: impl FnOnce(&mut config::Config),
) -> bool {
    save_config_or_notify(controls, pref, change)
}
