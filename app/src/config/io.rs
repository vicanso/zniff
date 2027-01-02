use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use zniff_core::config::*;

use super::raw::RawConfig;
use super::types::*;
use crate::i18n::{Lang, parse_pref};

fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

enum Read {
    Ready {
        config: Box<Config>,
        migrated_active: bool,
    },
    Missing,
    Broken(std::io::Error),
}

/// Reads `config.toml`, or the old one-file-per-setting layout the first time.
/// A broken file stays on disk and this returns the defaults.
///
/// Keyed by full config file path (`config_path_for(dir, dev)`) so concurrent
/// loads against distinct data directories (e.g. parallel tests or prod/dev)
/// never clobber one another's error state.
static LAST_LOAD_ERRORS: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();

fn load_error_map() -> &'static Mutex<HashMap<PathBuf, String>> {
    LAST_LOAD_ERRORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_load_error(dir: &Path, dev: bool, err: Option<String>) {
    let key = config_path_for(dir, dev);
    let mut map = load_error_map().lock().unwrap_or_else(|e| e.into_inner());
    match err {
        Some(msg) => {
            map.insert(key, msg);
        }
        None => {
            map.remove(&key);
        }
    }
}

#[allow(dead_code)]
pub fn last_load_error_for(dir: &Path, dev: bool) -> Option<String> {
    let key = config_path_for(dir, dev);
    load_error_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn take_last_load_error_for(dir: &Path, dev: bool) -> Option<String> {
    let key = config_path_for(dir, dev);
    load_error_map()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn load(dir: &Path) -> Config {
    load_mode(dir, false)
}

const CONFIG_CACHE_CAP: usize = if cfg!(test) { 64 } else { 8 };

struct CachedConfig {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    config: Config,
}

static CONFIG_CACHE: OnceLock<Mutex<Vec<CachedConfig>>> = OnceLock::new();

fn config_cache() -> &'static Mutex<Vec<CachedConfig>> {
    CONFIG_CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

pub(super) fn config_stamp(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

fn cache_get(path: &Path, modified: SystemTime, len: u64) -> Option<Config> {
    let guard = config_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard
        .iter()
        .find(|cached| {
            cached.path == path && cached.modified == Some(modified) && cached.len == len
        })
        .map(|cached| cached.config.clone())
}

fn cache_put(path: PathBuf, modified: Option<SystemTime>, len: u64, config: Config) {
    let mut guard = config_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|cached| cached.path != path);
    if guard.len() >= CONFIG_CACHE_CAP {
        guard.remove(0);
    }
    guard.push(CachedConfig {
        path,
        modified,
        len,
        config,
    });
}

pub(super) fn cache_invalidate(path: &Path) {
    let mut guard = config_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|cached| cached.path != path);
}

#[cfg(test)]
std::thread_local! {
    pub(super) static TEST_DISK_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn load_mode_ext(dir: &Path, dev: bool) -> (Config, Option<String>) {
    load_mode_ext_with_cache(dir, dev, cfg!(not(test)))
}

pub(super) fn load_mode_ext_with_cache(
    dir: &Path,
    dev: bool,
    use_cache: bool,
) -> (Config, Option<String>) {
    let _guard = lock();
    let path = config_path_for(dir, dev);
    if use_cache
        && let Some((Some(modified), len)) = config_stamp(&path)
        && let Some(cached) = cache_get(&path, modified, len)
    {
        set_load_error(dir, dev, None);
        return (cached, None);
    }
    match read_config(dir, dev) {
        Read::Ready {
            mut config,
            mut migrated_active,
        } => {
            if ensure_trial_started(&mut config) {
                migrated_active = true;
            }
            if migrated_active {
                let _ = store_unlocked(dir, dev, &config);
            } else if let Some((Some(modified), len)) = config_stamp(&path) {
                cache_put(path, Some(modified), len, (*config).clone());
            }
            set_load_error(dir, dev, None);
            (*config, None)
        }
        Read::Broken(err) => {
            cache_invalidate(&path);
            let msg = err.to_string();
            set_load_error(dir, dev, Some(msg.clone()));
            (Config::default_for(dev), Some(msg))
        }
        Read::Missing if dev => {
            cache_invalidate(&path);
            let mut config = Config::default_for(true);
            ensure_trial_started(&mut config);
            let _ = store_unlocked(dir, true, &config);
            set_load_error(dir, dev, None);
            (config, None)
        }
        Read::Missing => {
            cache_invalidate(&path);
            let mut config = migrate_legacy(dir);
            ensure_trial_started(&mut config);
            if store_unlocked(dir, false, &config).is_ok() {
                remove_legacy(dir);
            }
            set_load_error(dir, dev, None);
            (config, None)
        }
    }
}

/// Reads `config.toml` (`dev == false`) or `config.dev.toml` (`dev == true`).
/// Dev mode never touches `config.toml` or legacy single-setting files.
pub fn load_mode(dir: &Path, dev: bool) -> Config {
    load_mode_ext(dir, dev).0
}

/// Changes one or more fields and writes the whole file back.
/// A broken `config.toml` is left untouched.
#[cfg_attr(not(test), allow(dead_code))]
pub fn update(dir: &Path, change: impl FnOnce(&mut Config)) -> Result<()> {
    update_mode(dir, false, change)
}

pub fn config_path_for(dir: &Path, dev: bool) -> std::path::PathBuf {
    dir.join(config_file_name(dev))
}

pub fn backup_and_reset_mode(
    dir: &Path,
    dev: bool,
    current: &Config,
) -> Result<std::path::PathBuf> {
    let _guard = lock();
    let path = dir.join(config_file_name(dev));
    let base_name = config_file_name(dev);
    let mut backup = dir.join(format!("{base_name}.broken"));
    if backup.exists() {
        let secs = crate::clock::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        backup = dir.join(format!("{base_name}.broken.{secs}"));
    }
    if path.exists() {
        fs::copy(&path, &backup)?;
    }
    let normalized = normalize_for(current.clone(), dev);
    store_unlocked(dir, dev, &normalized)?;
    set_load_error(dir, dev, None);
    Ok(backup)
}

pub fn update_mode(dir: &Path, dev: bool, change: impl FnOnce(&mut Config)) -> Result<()> {
    update_mode_with_cache(dir, dev, cfg!(not(test)), change)
}

pub(super) fn update_mode_with_cache(
    dir: &Path,
    dev: bool,
    use_cache: bool,
    change: impl FnOnce(&mut Config),
) -> Result<()> {
    let _guard = lock();
    let path = config_path_for(dir, dev);
    let cached = if use_cache && let Some((Some(modified), len)) = config_stamp(&path) {
        cache_get(&path, modified, len)
    } else {
        None
    };
    let (mut config, missing_legacy) = if let Some(cached) = cached {
        (cached, false)
    } else {
        match read_config(dir, dev) {
            Read::Ready { config, .. } => (*config, false),
            Read::Missing if dev => (Config::default_for(true), false),
            Read::Missing => (migrate_legacy(dir), true),
            Read::Broken(err) => {
                cache_invalidate(&path);
                set_load_error(dir, dev, Some(err.to_string()));
                return Err(err);
            }
        }
    };
    ensure_trial_started(&mut config);
    change(&mut config);
    config = normalize_for(config, dev);
    store_unlocked(dir, dev, &config)?;
    if missing_legacy {
        remove_legacy(dir);
    }
    set_load_error(dir, dev, None);
    Ok(())
}

fn read_config(dir: &Path, dev: bool) -> Read {
    #[cfg(test)]
    TEST_DISK_READS.with(|count| count.set(count.get() + 1));
    let path = dir.join(config_file_name(dev));
    match fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<RawConfig>(&text) {
            Ok(raw) => {
                let had_active = raw.active_profile.is_some();
                let config = normalize_for(Config::from(raw), dev);
                let migrated_active = !had_active && !config.active_profile.is_empty();
                Read::Ready {
                    config: Box::new(config),
                    migrated_active,
                }
            }
            Err(err) => Read::Broken(std::io::Error::new(ErrorKind::InvalidData, err)),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => Read::Missing,
        Err(err) => Read::Broken(err),
    }
}

pub(super) fn migrate_legacy(dir: &Path) -> Config {
    let mut config = Config::default();
    if let Some(text) = read_legacy(dir, "listen-port")
        && let Some(port) = crate::present::parse_port(&text)
    {
        config.listen_port = port;
    }
    if let Some(text) = read_legacy(dir, "listen-all") {
        config.listen_all = text.trim() == "1";
    }
    if let Some(text) = read_legacy(dir, "use-system-proxy") {
        config.use_system_proxy = text.trim() == "1";
    }
    if let Some(text) = read_legacy(dir, "language") {
        config.language = language_name(parse_pref(&text));
    }
    if let Some(text) = read_legacy(dir, "bypass-hosts") {
        config.bypass_hosts = text;
    }
    if let Some(text) = read_legacy(dir, "rules") {
        config.rules = text;
    }
    if let Some(text) = read_legacy(dir, "upstream-proxy") {
        config.upstream_proxy = text;
    }
    config
}

pub fn language_name(lang: Option<Lang>) -> Option<String> {
    lang.map(|lang| {
        match lang {
            Lang::Zh => "zh",
            Lang::En => "en",
        }
        .to_string()
    })
}

pub(super) fn normalize_for(mut config: Config, dev: bool) -> Config {
    if config.listen_port == 0 {
        config.listen_port = default_listen_port(dev);
    }
    config.language = language_name(config.language.as_deref().and_then(parse_pref));
    config.ui_font = sanitize_font_family(&config.ui_font);
    config.mono_font = sanitize_font_family(&config.mono_font);
    config.ui_zoom = clamp_ui_zoom(config.ui_zoom);
    config.max_body_mb = clamp_max_body_mb(config.max_body_mb);
    config.active_layout = sanitize_layout_id_pref(&config.active_layout);
    let clean_panes = sanitize_layout_pane_sizes(std::mem::take(&mut config.layout_pane_sizes));
    config.layout_pane_sizes = clean_panes;
    config.sidebar_width = clamp_sidebar_width(config.sidebar_width);
    config.list_width = clamp_list_width(config.list_width);
    config.window_width = clamp_window_width(config.window_width);
    config.window_height = clamp_window_height(config.window_height);
    config.window_display_id = config
        .window_display_id
        .as_deref()
        .and_then(parse_window_display_id)
        .map(format_window_display_id);
    config.window_mode = normalize_window_mode(&config.window_mode);
    if config.window_x.is_none() || config.window_y.is_none() {
        config.window_x = None;
        config.window_y = None;
    }
    clamp_column_widths(&mut config.column_widths);
    clamp_column_widths(&mut config.column_widths_top_bottom);
    config.column_order = normalize_column_order(&config.column_order);
    config.folded_cards = normalize_folded_cards(&config.folded_cards);
    config.relay_url = config.relay_url.trim().to_string();
    config.relay_token = config.relay_token.trim().to_string();
    config.relay_view_auth = config.relay_view_auth.trim().to_string();
    config.web_auth = config.web_auth.trim().to_string();
    config.proxy_auth = config.proxy_auth.trim().to_string();
    config.allow_hosts = config.allow_hosts.trim().to_string();
    config.ssl_keylog_path = config.ssl_keylog_path.trim().to_string();
    config.update_mirror_url =
        normalize_update_mirror_url(&config.update_mirror_url).unwrap_or_default();
    config.external_ca = normalize_external_ca(&config.external_ca);
    config.license_key = config.license_key.trim().to_string();
    clamp_saved_filters(&mut config.saved_filters);
    clamp_saved_rules(&mut config.saved_rules);
    migrate_saved_profiles(&mut config);
    clamp_profile_history(&mut config.profile_history);
    let active = config.active_profile.trim();
    config.active_profile = if active.is_empty() {
        String::new()
    } else {
        config
            .saved_profiles
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(active))
            .map(|preset| preset.name.clone())
            .unwrap_or_default()
    };
    config
}

fn ensure_trial_started(config: &mut Config) -> bool {
    if !crate::license::is_commercial_build() {
        return false;
    }
    if config.trial_started_at == 0 {
        config.trial_started_at = crate::license::clock_unix_secs().max(1);
        true
    } else {
        false
    }
}

fn migrate_saved_profiles(config: &mut Config) {
    migrate_saved_profiles_from(
        &config.saved_filters,
        &config.saved_rules,
        &mut config.saved_profiles,
    );
}

pub(super) fn migrate_saved_profiles_from(
    saved_filters: &[String],
    saved_rules: &[SavedRuleSet],
    saved_profiles: &mut Vec<SavedProfile>,
) {
    if !saved_profiles.is_empty() {
        clamp_saved_profiles(saved_profiles);
        return;
    }
    for entry in saved_filters {
        let (name, expr) = entry.split_once('\t').unwrap_or(("", entry));
        let expr = expr.trim();
        if expr.is_empty() {
            continue;
        }
        let name = name.trim();
        saved_profiles.push(SavedProfile {
            name: if name.is_empty() {
                expr.chars().take(28).collect()
            } else {
                name.to_string()
            },
            filter: expr.to_string(),
            bypass_hosts: String::new(),
            rules: String::new(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        });
    }
    for rule in saved_rules {
        let rules = rule.rules.trim();
        if rules.is_empty() {
            continue;
        }
        let name = rule.name.trim();
        saved_profiles.push(SavedProfile {
            name: if name.is_empty() {
                rules.lines().next().unwrap_or("规则").trim().to_string()
            } else {
                name.to_string()
            },
            filter: String::new(),
            bypass_hosts: String::new(),
            rules: rules.to_string(),
            upstream_proxy: String::new(),
            rules_enabled: true,
            breaks_enabled: true,
            show_tunnel_failures: false,
        });
    }
    clamp_saved_profiles(saved_profiles);
}

const SAVED_PROFILE_CAP: usize = 16;
pub const PROFILE_HISTORY_CAP: usize = 10;

pub fn same_profile_content(a: &SavedProfile, b: &SavedProfile) -> bool {
    a.filter.trim() == b.filter.trim()
        && a.bypass_hosts.trim() == b.bypass_hosts.trim()
        && a.rules.trim() == b.rules.trim()
        && a.upstream_proxy.trim() == b.upstream_proxy.trim()
        && a.rules_enabled == b.rules_enabled
        && a.breaks_enabled == b.breaks_enabled
        && a.show_tunnel_failures == b.show_tunnel_failures
}

pub(super) fn clamp_profile_history(items: &mut Vec<SavedProfile>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        if item.filter.trim().is_empty()
            && item.bypass_hosts.trim().is_empty()
            && item.rules.trim().is_empty()
            && item.upstream_proxy.trim().is_empty()
        {
            continue;
        }
        let name = if name.is_empty() {
            "配置".to_string()
        } else {
            name
        };
        let normalized = SavedProfile {
            name,
            filter: item.filter.trim().to_string(),
            bypass_hosts: item.bypass_hosts.trim().to_string(),
            rules: item.rules.trim().to_string(),
            upstream_proxy: item.upstream_proxy.trim().to_string(),
            rules_enabled: item.rules_enabled,
            breaks_enabled: item.breaks_enabled,
            show_tunnel_failures: item.show_tunnel_failures,
        };
        if kept
            .iter()
            .any(|existing: &SavedProfile| same_profile_content(existing, &normalized))
        {
            continue;
        }
        kept.push(normalized);
        if kept.len() == PROFILE_HISTORY_CAP {
            break;
        }
    }
    *items = kept;
}

pub(super) fn clamp_saved_profiles(items: &mut Vec<SavedProfile>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        let filter = item.filter.trim().to_string();
        let bypass_hosts = item.bypass_hosts.trim().to_string();
        let rules = item.rules.trim().to_string();
        let upstream_proxy = item.upstream_proxy.trim().to_string();
        if filter.is_empty()
            && bypass_hosts.is_empty()
            && rules.is_empty()
            && upstream_proxy.is_empty()
        {
            continue;
        }
        let name = if name.is_empty() {
            "配置".to_string()
        } else {
            name
        };
        if kept
            .iter()
            .any(|existing: &SavedProfile| existing.name.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        kept.push(SavedProfile {
            name,
            filter,
            bypass_hosts,
            rules,
            upstream_proxy,
            rules_enabled: item.rules_enabled,
            breaks_enabled: item.breaks_enabled,
            show_tunnel_failures: item.show_tunnel_failures,
        });
        if kept.len() == SAVED_PROFILE_CAP {
            break;
        }
    }
    *items = kept;
}

const SAVED_FILTER_CAP: usize = 16;
const SAVED_RULE_CAP: usize = 16;

pub(super) fn clamp_saved_filters(items: &mut Vec<String>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let item = item.trim().to_string();
        if item.is_empty() || kept.iter().any(|existing: &String| existing == &item) {
            continue;
        }
        kept.push(item);
        if kept.len() == SAVED_FILTER_CAP {
            break;
        }
    }
    *items = kept;
}

pub(super) fn clamp_saved_rules(items: &mut Vec<SavedRuleSet>) {
    let mut kept = Vec::new();
    for item in items.drain(..) {
        let name = item.name.trim().to_string();
        let rules = item.rules.trim().to_string();
        if rules.is_empty()
            || kept
                .iter()
                .any(|existing: &SavedRuleSet| existing.name == name && existing.rules == rules)
        {
            continue;
        }
        let name = if name.is_empty() {
            rules.lines().next().unwrap_or("规则").trim().to_string()
        } else {
            name
        };
        kept.push(SavedRuleSet { name, rules });
        if kept.len() == SAVED_RULE_CAP {
            break;
        }
    }
    *items = kept;
}

fn read_legacy(dir: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dir.join(name)).ok()
}

pub(super) fn remove_legacy(dir: &Path) {
    for name in LEGACY {
        let _ = fs::remove_file(dir.join(name));
    }
}

fn store_unlocked(dir: &Path, dev: bool, config: &Config) -> Result<()> {
    let path = dir.join(config_file_name(dev));
    let text = toml::to_string_pretty(config)
        .map_err(|err| std::io::Error::new(ErrorKind::InvalidData, err))?;
    write_atomic(&path, &text)?;
    if let Some((modified, len)) = config_stamp(&path) {
        cache_put(path, modified, len, config.clone());
    } else {
        cache_invalidate(&path);
    }
    Ok(())
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = temp_path(path);
    fs::write(&tmp, text)?;
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}
