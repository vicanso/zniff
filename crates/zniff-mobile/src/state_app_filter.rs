//! Android per-app VPN capture filter state, validation, and single-entry sheet transitions.

use nsh_core::{JsonValue, prelude::*};
use zniff_core::i18n::{Lang, t};

use crate::host_bridge::{CapturableAppEntry, HostCommand, VpnAllowedAppsPayload};
use crate::state::MobileAppState;

/// Reactive state slice backing the Android `Target Apps` (`VpnSetAllowedApps`) modal sheet.
#[derive(Clone, Copy)]
pub struct AppFilterSheetSignals {
    pub supported: Signal<bool>,
    pub full_list: Signal<bool>,
    pub loading: Signal<bool>,
    pub saving: Signal<bool>,
    pub open: Signal<bool>,
    pub apps: Signal<Vec<CapturableAppEntry>>,
    pub selected_packages: Signal<Vec<String>>,
    pub draft_packages: Signal<Vec<String>>,
    pub search_query: Signal<String>,
    pub hide_system: Signal<bool>,
    pub package_input: Signal<String>,
    pub package_error: Signal<Option<String>>,
    pub load_error: Signal<Option<String>>,
}

impl AppFilterSheetSignals {
    pub fn new(supported: bool) -> Self {
        Self {
            supported: signal(supported),
            full_list: signal(false),
            loading: signal(false),
            saving: signal(false),
            open: signal(false),
            apps: signal(Vec::new()),
            selected_packages: signal(Vec::new()),
            draft_packages: signal(Vec::new()),
            search_query: signal(String::new()),
            hide_system: signal(true),
            package_input: signal(String::new()),
            package_error: signal(None),
            load_error: signal(None),
        }
    }
}

/// Validates an Android package ID (`>= 2` dot-separated `[a-zA-Z][a-zA-Z0-9_]*` segments).
pub fn is_valid_android_package_id(raw: &str) -> bool {
    let mut count = 0usize;
    raw.trim().split('.').all(|seg| {
        count += 1;
        let mut chars = seg.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }) && count >= 2
}

/// Compact summary label displayed on the Settings `Target Apps` row.
pub fn app_filter_summary_label(count: usize, lang: Lang) -> String {
    match (count, lang) {
        (0, _) => t(lang, "全部应用", "All Apps").into(),
        (_, Lang::Zh) => format!("已选 {count} 个"),
        (_, Lang::En) => format!("{count} Selected"),
    }
}

/// Section header label inside the `Target Apps` sheet reflecting draft count.
pub fn app_filter_selection_header(count: usize, lang: Lang) -> String {
    match (count, lang) {
        (0, _) => t(lang, "目标应用（全部应用）", "Target Apps (All Apps)").into(),
        (_, Lang::Zh) => format!("已选目标应用（{count}）"),
        (_, Lang::En) => format!("Selected Target Apps ({count})"),
    }
}

fn sanitize_packages(items: impl IntoIterator<Item = String>) -> Vec<String> {
    items.into_iter().fold(Vec::new(), |mut out, raw| {
        let pkg = raw.trim();
        if !pkg.is_empty() && !out.iter().any(|x| x == pkg) {
            out.push(pkg.to_string());
        }
        out
    })
}

fn parse_pkg_array(val: Option<&JsonValue>) -> Option<Vec<String>> {
    let items = val?.as_array()?.iter().filter_map(JsonValue::as_str);
    Some(sanitize_packages(items.map(str::to_string)))
}

impl MobileAppState {
    /// Single state-transition reset helper clearing transient search/draft inputs on open/close.
    fn reset_app_filter_transients(&self) {
        let af = self.app_filter;
        af.search_query.set(String::new());
        af.hide_system.set(true);
        af.package_input.set(String::new());
        af.package_error.set(None);
        af.load_error.set(None);
        af.saving.set(false);
        af.draft_packages.set(af.selected_packages.get_untracked());
    }

    pub fn sync_app_filter_on_init(&self) {
        if self.app_filter.supported.get_untracked() {
            self.fetch_capturable_apps(false);
        }
    }

    pub fn open_app_filter_sheet(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::TransparentProxy) {
            return;
        }
        self.reset_app_filter_transients();
        self.app_filter.open.set(true);
        self.fetch_capturable_apps(true);
    }

    pub fn close_app_filter_sheet(&self) {
        self.app_filter.open.set(false);
        self.app_filter.loading.set(false);
        self.reset_app_filter_transients();
    }

    pub fn toggle_app_filter_package(&self, package_name: &str) {
        let pkg = package_name.trim();
        if pkg.is_empty() {
            return;
        }
        self.app_filter.draft_packages.update(|list| {
            if let Some(pos) = list.iter().position(|x| x == pkg) {
                list.remove(pos);
            } else {
                list.push(pkg.to_string());
            }
        });
    }

    pub fn add_app_filter_package(&self) {
        let af = self.app_filter;
        let raw = af.package_input.get_untracked();
        let pkg = raw.trim();
        if !is_valid_android_package_id(pkg) {
            let zh = "包名格式无效（至少两段，如 com.vicanso.dev.demo）";
            let en = "Invalid package ID (use >= 2 segments, e.g. com.vicanso.dev.demo)";
            return af.package_error.set(Some(t(self.lang(), zh, en).into()));
        }
        af.package_error.set(None);
        af.draft_packages.update(|l| {
            if !l.iter().any(|x| x == pkg) {
                l.push(pkg.to_string());
            }
        });
        af.package_input.set(String::new());
    }

    pub fn save_app_filter_sheet(&self) {
        if !self.require_pro_feature(zniff_core::license::ProFeature::TransparentProxy) {
            return;
        }
        let af = self.app_filter;
        if af.saving.get_untracked() {
            return;
        }
        let packages = sanitize_packages(af.draft_packages.get_untracked());
        af.saving.set(true);
        let st = self.clone();
        self.root_owner.run(move || {
            spawn(async move {
                let p = VpnAllowedAppsPayload {
                    packages: packages.clone(),
                };
                let res = st.host.call(HostCommand::VpnSetAllowedApps(p)).await;
                st.finish_save_app_filter(res, packages);
            });
        });
    }

    fn fetch_capturable_apps(&self, show_loading: bool) {
        if show_loading {
            self.app_filter.loading.set(true);
            self.app_filter.load_error.set(None);
        }
        let st = self.clone();
        self.root_owner.run(move || {
            spawn(async move {
                let res = st.host.call(HostCommand::VpnListApps).await;
                st.finish_fetch_capturable_apps(res, show_loading);
            });
        });
    }

    fn finish_fetch_capturable_apps(&self, res: Result<JsonValue, String>, show_loading: bool) {
        let af = self.app_filter;
        if show_loading {
            af.loading.set(false);
        }
        let Ok(reply) = res else {
            if show_loading {
                af.load_error.set(res.err());
            }
            return;
        };
        if let Some(sup) = reply.get("supported").and_then(JsonValue::as_bool) {
            af.supported.set(sup);
            if !sup && af.open.get_untracked() {
                self.close_app_filter_sheet();
            }
            if !sup {
                return;
            }
        }
        if let Some(full) = reply.get("full_list").and_then(JsonValue::as_bool) {
            af.full_list.set(full);
        }
        if let Some(arr) = reply.get("apps").and_then(JsonValue::as_array) {
            let apps = arr.iter().filter_map(|v| {
                serde_json::from_value::<CapturableAppEntry>(v.clone())
                    .ok()
                    .filter(|e| !e.package_name.trim().is_empty())
            });
            af.apps.set(apps.collect());
        }
        if let Some(next) = parse_pkg_array(reply.get("selected_packages")) {
            let prev = af.selected_packages.get_untracked();
            af.selected_packages.set(next.clone());
            if af.draft_packages.get_untracked() == prev {
                af.draft_packages.set(next);
            }
        }
    }

    fn finish_save_app_filter(&self, res: Result<JsonValue, String>, submitted: Vec<String>) {
        self.app_filter.saving.set(false);
        let Ok(reply) = res else {
            return self.notify_raw(res.unwrap_err(), true);
        };
        let sel = parse_pkg_array(reply.get("selected_packages")).unwrap_or(submitted);
        self.app_filter.selected_packages.set(sel);
        self.close_app_filter_sheet();
        let restart = reply.get("needs_restart").and_then(JsonValue::as_bool);
        let changed = restart.unwrap_or_else(|| self.capturing.get_untracked());
        let zh = if changed {
            "已保存目标应用，重新开始抓包后生效"
        } else {
            "已保存目标应用设置"
        };
        let en = if changed {
            "Target apps saved; restart capture to apply"
        } else {
            "Target apps saved"
        };
        self.notify(zh, en, false);
    }
}
