#[allow(unused_imports)]
use super::super::*;

pub(crate) fn ui_save_pref(
    controls: &Controls,
    pref: PrefName,
    change: impl FnOnce(&mut config::Config),
) -> bool {
    save_config_or_notify(controls, pref, change)
}

/// Opens a local folder in the host OS file manager via NSH `open_path` (no-op in tests).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_folder_in_system(dir: std::path::PathBuf) {
    #[cfg(not(test))]
    {
        let abs = std::fs::canonicalize(&dir).unwrap_or(dir);
        drop(open_path(abs));
    }
    #[cfg(test)]
    let _ = dir;
}
