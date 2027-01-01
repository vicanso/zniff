use std::fs;
use std::io::ErrorKind;

use super::super::*;
use super::Scratch;
use crate::present::DEFAULT_PORT;

#[test]
fn system_proxy_is_on_only_for_the_old_one_file() {
    for (text, on) in [
        ("", false),
        ("0\n", false),
        ("true", false),
        ("1", true),
        ("1\n", true),
    ] {
        let dir = Scratch::new();
        fs::write(dir.path().join("use-system-proxy"), text).unwrap();
        assert_eq!(load(dir.path()).use_system_proxy, on, "{text:?}");
    }
    let empty = Scratch::new();
    assert!(!load(empty.path()).use_system_proxy);
}

#[test]
fn legacy_files_become_one_toml() {
    let dir = Scratch::new();
    fs::write(dir.path().join("listen-port"), "8877\n").unwrap();
    fs::write(dir.path().join("listen-all"), "1\n").unwrap();
    fs::write(dir.path().join("language"), "zh\n").unwrap();
    fs::write(dir.path().join("rules"), "break example.com /api\n").unwrap();
    fs::write(dir.path().join("upstream-proxy"), "127.0.0.1:9").unwrap();

    let config = load(dir.path());
    assert_eq!(config.listen_port, 8877);
    assert!(config.listen_all);
    assert!(!config.use_system_proxy);
    assert_eq!(config.language.as_deref(), Some("zh"));
    assert_eq!(config.rules, "break example.com /api\n");
    assert_eq!(config.upstream_proxy, "127.0.0.1:9");
    assert!(dir.path().join("config.toml").is_file());
    assert!(!dir.path().join("listen-port").exists());
    assert!(!dir.path().join("language").exists());
    assert!(!dir.path().join("rules").exists());

    let again = load(dir.path());
    assert_eq!(again, config);
}

#[test]
fn update_keeps_the_other_fields() {
    let dir = Scratch::new();
    fs::write(dir.path().join("bypass-hosts"), "*.pin.dev\n").unwrap();
    load(dir.path());
    update(dir.path(), |config| {
        config.listen_port = 8080;
        config.rules = "map-local / \"quoted\"\n# keep\n".to_string();
    })
    .unwrap();
    update(dir.path(), |config| {
        config.language = Some("en".to_string())
    })
    .unwrap();
    update(dir.path(), |config| config.language = None).unwrap();

    let config = load(dir.path());
    assert_eq!(config.listen_port, 8080);
    assert_eq!(config.bypass_hosts, "*.pin.dev\n");
    assert_eq!(config.rules, "map-local / \"quoted\"\n# keep\n");
    assert_eq!(config.language, None);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("language"));
    assert!(text.contains("quoted"));
}

#[test]
fn zero_port_and_a_broken_file_do_not_wipe_settings() {
    let dir = Scratch::new();
    fs::write(
        dir.path().join("config.toml"),
        "listen_port = 0\nlisten_all = true\n",
    )
    .unwrap();
    assert_eq!(load(dir.path()).listen_port, DEFAULT_PORT);
    assert!(load(dir.path()).listen_all);

    fs::write(dir.path().join("config.toml"), "listen_port = \"").unwrap();
    let broken = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert_eq!(load(dir.path()).listen_port, DEFAULT_PORT);
    let err = update(dir.path(), |config| config.listen_port = 9).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(dir.path().join("config.toml")).unwrap(),
        broken
    );
}

#[test]
fn list_layout_keeps_today_columns_and_clamps_width() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    let config = load(dir.path());
    assert!(
        config.show_id
            && config.show_method
            && config.show_status
            && config.show_path
            && config.show_gap
            && config.show_elapsed
            && config.show_size
    );
    assert!(!config.show_protocol && !config.show_host && !config.show_client_ip);
    assert_eq!(config.list_width, LIST_WIDTH_DEFAULT);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("show_status"), "{text}");
    assert!(!text.contains("show_method"), "{text}");
    assert!(!text.contains("show_client_ip"), "{text}");
    assert!(!text.contains("list_width"), "{text}");

    update(dir.path(), |config| {
        config.show_protocol = true;
        config.show_client_ip = true;
        config.show_size = false;
        config.list_width = 9_999;
    })
    .unwrap();
    let config = load(dir.path());
    assert!(config.show_protocol);
    assert!(config.show_client_ip);
    assert!(!config.show_size);
    assert!(config.show_status);
    assert_eq!(config.list_width, LIST_WIDTH_MAX);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("show_protocol = true"), "{text}");
    assert!(text.contains("show_client_ip = true"), "{text}");
    assert!(text.contains("show_size = false"), "{text}");
    assert!(!text.contains("show_status"), "{text}");
    assert!(!text.contains("show_host"), "{text}");
    assert!(
        text.contains(&format!("list_width = {LIST_WIDTH_MAX}")),
        "{text}"
    );

    fs::write(
        dir.path().join("config.toml"),
        "list_width = 10\nshow_path = false\n",
    )
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.list_width, LIST_WIDTH_MIN);
    assert!(!config.show_path);
    assert!(config.show_gap);
    assert!(!config.show_protocol);
    assert!(config.default_pretty);
}

#[test]
fn column_widths_clamp_and_drop_unknown_keys() {
    let dir = Scratch::new();
    update(dir.path(), |config| {
        config.column_widths.insert("path".into(), 9_999);
        config.column_widths.insert("method".into(), 1);
        config.column_widths.insert("nope".into(), 80);
    })
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.column_widths.get("path").copied(), Some(800));
    assert_eq!(config.column_widths.get("method").copied(), Some(56));
    assert!(!config.column_widths.contains_key("nope"));
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("path = 800"), "{text}");
    assert!(!text.contains("nope"), "{text}");
}

#[test]
fn size_column_width_default_is_74() {
    let limit = column_width_limit("size").unwrap();
    assert_eq!(limit.default, 74);
    assert_eq!(limit.min, 48);
}

#[test]
fn id_column_width_accounts_for_left_list_inset() {
    let limit = column_width_limit("id").unwrap();
    assert_eq!(limit.default, 46);
    assert_eq!(limit.min, 42);
}

#[test]
fn default_pretty_stays_on_unless_the_file_turns_it_off() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    assert!(load(dir.path()).default_pretty);
    update(dir.path(), |config| config.default_pretty = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("default_pretty = false"), "{text}");
    assert!(!load(dir.path()).default_pretty);
    update(dir.path(), |config| config.default_pretty = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("default_pretty"), "{text}");
}

#[test]
fn default_json_tree_defaults_off_and_persists() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    assert!(!load(dir.path()).default_json_tree);
    update(dir.path(), |config| config.default_json_tree = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("default_json_tree = true"), "{text}");
    assert!(load(dir.path()).default_json_tree);
    update(dir.path(), |config| config.default_json_tree = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("default_json_tree"), "{text}");
}

#[test]
fn show_non_http_defaults_off_and_persists() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    assert!(!load(dir.path()).show_non_http);
    update(dir.path(), |config| config.show_non_http = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("show_non_http = true"), "{text}");
    assert!(load(dir.path()).show_non_http);
    update(dir.path(), |config| config.show_non_http = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("show_non_http"), "{text}");
}

#[test]
fn tunnel_failures_stay_hidden_unless_the_file_shows_them() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    assert!(!load(dir.path()).show_tunnel_failures);
    update(dir.path(), |config| config.show_tunnel_failures = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("show_tunnel_failures = true"), "{text}");
    assert!(load(dir.path()).show_tunnel_failures);
    update(dir.path(), |config| config.show_tunnel_failures = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("show_tunnel_failures"), "{text}");
}

#[test]
fn filter_text_is_kept_and_absent_until_set() {
    let dir = Scratch::new();
    fs::write(
        dir.path().join("config.toml"),
        "listen_port = 8877\nrecent_filters = [\"api.test\"]\n",
    )
    .unwrap();
    let config = load(dir.path());
    assert!(config.filter.is_empty());
    update(dir.path(), |config| {
        config.filter = "api.test".into();
    })
    .unwrap();
    let loaded = load(dir.path());
    assert_eq!(loaded.filter, "api.test");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("recent_filters"), "{text}");
    update(dir.path(), |config| {
        config.filter.clear();
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("filter"), "{text}");
}

#[test]
fn capturing_stays_off_unless_the_file_says_so() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8877\n").unwrap();
    assert!(!load(dir.path()).capturing);
    update(dir.path(), |config| config.capturing = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("capturing = true"), "{text}");
    assert!(load(dir.path()).capturing);
    update(dir.path(), |config| config.capturing = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("capturing"), "{text}");
}

#[test]
fn dev_mode_isolates_config_file_and_default_port() {
    let dir = Scratch::new();
    fs::write(
        dir.path().join("config.toml"),
        "listen_port = 8877\ncapturing = true\nrules = \"break prod.test /\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("listen-port"), "9000\n").unwrap();

    let dev = load_mode(dir.path(), true);
    assert_eq!(dev.listen_port, DEV_DEFAULT_PORT);
    assert!(!dev.capturing);
    assert!(dev.rules.is_empty());
    assert!(dir.path().join("config.dev.toml").is_file());
    assert!(dir.path().join("listen-port").is_file());

    update_mode(dir.path(), true, |config| {
        config.rules = "delay dev.test / 100ms".into();
        config.listen_port = 0;
    })
    .unwrap();

    let dev_again = load_mode(dir.path(), true);
    assert_eq!(dev_again.listen_port, DEV_DEFAULT_PORT);
    assert_eq!(dev_again.rules, "delay dev.test / 100ms");

    let prod = load_mode(dir.path(), false);
    assert_eq!(prod.listen_port, 8877);
    assert!(prod.capturing);
    assert_eq!(prod.rules, "break prod.test /");

    assert!(is_dev_env(Some("1")));
    assert!(is_dev_env(Some(" true ")));
    assert!(!is_dev_env(Some("0")));
    assert!(!is_dev_env(None));
}

#[test]
fn system_mono_font_defaults_off_and_persists() {
    let dir = Scratch::new();
    assert!(!load(dir.path()).system_mono_font);
    update(dir.path(), |config| config.system_mono_font = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("system_mono_font = true"), "{text}");
    assert!(load(dir.path()).system_mono_font);
    update(dir.path(), |config| config.system_mono_font = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("system_mono_font"), "{text}");
}

#[test]
fn font_preset_and_custom_fonts_round_trip_and_sanitize() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert_eq!(initial.font_preset, FontPreset::Default);
    assert!(initial.ui_font.is_empty());
    assert!(initial.mono_font.is_empty());

    // Legacy `system_mono_font = true` promotes Default preset to System.
    fs::write(dir.path().join("config.toml"), "system_mono_font = true\n").unwrap();
    let promoted = load(dir.path());
    assert_eq!(promoted.font_preset, FontPreset::System);
    assert!(promoted.system_mono_font);

    // Save custom preset + sanitized UI/Mono fonts.
    update(dir.path(), |config| {
        config.font_preset = FontPreset::Developer;
        config.system_mono_font = false;
        config.ui_font = "  Inter,\n PingFang SC\x07, sans-serif , ".to_string();
        config.mono_font = "  Fira Code\t, Menlo ".to_string();
    })
    .unwrap();
    let reloaded = load(dir.path());
    assert_eq!(reloaded.font_preset, FontPreset::Developer);
    assert_eq!(reloaded.ui_font, "Inter, PingFang SC, sans-serif");
    assert_eq!(reloaded.mono_font, "Fira Code , Menlo");

    // Unknown font_preset falls back cleanly and length caps at 256.
    let too_long = "A".repeat(300);
    let capped = sanitize_font_family(&too_long);
    assert_eq!(capped.len(), 256);
    assert_eq!(FontPreset::parse("unknown_preset"), FontPreset::Default);

    // Resetting to defaults omits font keys from config.toml.
    update(dir.path(), |config| {
        config.font_preset = FontPreset::Default;
        config.ui_font.clear();
        config.mono_font.clear();
        config.system_mono_font = false;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("font_preset"), "{text}");
    assert!(!text.contains("ui_font"), "{text}");
    assert!(!text.contains("mono_font"), "{text}");
}

#[test]
fn minimize_to_tray_defaults_off_and_persists() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert!(initial.show_tray);
    assert!(!initial.minimize_to_tray);
    update(dir.path(), |config| config.minimize_to_tray = true).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("minimize_to_tray = true"), "{text}");
    assert!(!text.contains("show_tray"), "{text}");
    assert!(load(dir.path()).minimize_to_tray);
    update(dir.path(), |config| config.show_tray = false).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("show_tray = false"), "{text}");
    assert!(!text.contains("minimize_to_tray"), "{text}");
    let disabled = load(dir.path());
    assert!(!disabled.show_tray);
    assert!(!disabled.minimize_to_tray);
}

#[test]
fn theme_mode_and_ui_zoom_default_clamp_and_persist() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert_eq!(initial.theme_mode, ThemeMode::System);
    assert_eq!(initial.ui_zoom, UI_ZOOM_DEFAULT);

    update(dir.path(), |config| {
        config.theme_mode = ThemeMode::Dark;
        config.ui_zoom = 120;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("theme_mode = \"dark\""), "{text}");
    assert!(text.contains("ui_zoom = 120"), "{text}");
    let loaded = load(dir.path());
    assert_eq!(loaded.theme_mode, ThemeMode::Dark);
    assert_eq!(loaded.ui_zoom, 120);

    update(dir.path(), |config| {
        config.theme_mode = ThemeMode::Light;
        config.ui_zoom = 300;
    })
    .unwrap();
    let clamped = load(dir.path());
    assert_eq!(clamped.theme_mode, ThemeMode::Light);
    assert_eq!(clamped.ui_zoom, UI_ZOOM_MAX);

    update(dir.path(), |config| {
        config.theme_mode = ThemeMode::System;
        config.ui_zoom = UI_ZOOM_DEFAULT;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("theme_mode"), "{text}");
    assert!(!text.contains("ui_zoom"), "{text}");
    assert_eq!(clamp_ui_zoom(0), UI_ZOOM_DEFAULT);
    assert_eq!(clamp_ui_zoom(50), UI_ZOOM_MIN);
}

#[test]
fn reduce_transparency_defaults_false_persists_true_and_omits_default() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert!(!initial.reduce_transparency);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap_or_default();
    assert!(!text.contains("reduce_transparency"), "{text}");

    update(dir.path(), |config| {
        config.reduce_transparency = true;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("reduce_transparency = true"), "{text}");
    assert!(load(dir.path()).reduce_transparency);

    update(dir.path(), |config| {
        config.reduce_transparency = false;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("reduce_transparency"), "{text}");
    assert!(!load(dir.path()).reduce_transparency);
}

#[test]
fn full_url_and_ellipsize_persist_and_default_cleanly() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert!(!initial.show_full_url);
    assert_eq!(initial.ellipsize, ListEllipsize::Middle);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("show_full_url"), "{text}");
    assert!(!text.contains("ellipsize"), "{text}");

    update(dir.path(), |config| {
        config.show_full_url = true;
        config.ellipsize = ListEllipsize::Head;
    })
    .unwrap();
    let updated = load(dir.path());
    assert!(updated.show_full_url);
    assert_eq!(updated.ellipsize, ListEllipsize::Head);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("show_full_url = true"), "{text}");
    assert!(text.contains("ellipsize = \"head\""), "{text}");

    fs::write(
        dir.path().join("config.toml"),
        "ellipsize = \"tail\"\nshow_full_url = false\n",
    )
    .unwrap();
    let tail = load(dir.path());
    assert!(!tail.show_full_url);
    assert_eq!(tail.ellipsize, ListEllipsize::Tail);

    fs::write(dir.path().join("config.toml"), "ellipsize = \"invalid\"\n").unwrap();
    assert_eq!(load(dir.path()).ellipsize, ListEllipsize::Middle);
}

#[test]
fn relay_settings_default_empty_and_trim_on_write() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
    let config = load(dir.path());
    assert_eq!(config.relay_url, "");
    assert_eq!(config.relay_token, "");
    assert!(!config.relay_accept);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("relay_"), "{text}");

    update(dir.path(), |config| {
        config.relay_url = "  http://10.1.2.3:9/  ".into();
        config.relay_token = "\tsecret\t".into();
        config.relay_accept = true;
    })
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.relay_url, "http://10.1.2.3:9/");
    assert_eq!(config.relay_token, "secret");
    assert!(config.relay_accept);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("relay_accept = true"), "{text}");

    update(dir.path(), |config| {
        config.relay_url.clear();
        config.relay_token.clear();
        config.relay_accept = false;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("relay_"), "{text}");
}

#[test]
fn proxy_auth_persists_at_machine_level_and_resolves_overrides() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
    let config = load(dir.path());
    assert_eq!(config.proxy_auth, "");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("proxy_auth"), "{text}");

    update(dir.path(), |config| {
        config.proxy_auth = "  alice:s3cr3t  ".into();
    })
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.proxy_auth, "alice:s3cr3t");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("proxy_auth = \"alice:s3cr3t\""), "{text}");

    update(dir.path(), |config| config.proxy_auth.clear()).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("proxy_auth"), "{text}");

    assert_eq!(
        resolve_proxy_auth(Some("cli:pw"), Some("env:pw"), "cfg:pw"),
        "cli:pw"
    );
    assert_eq!(
        resolve_proxy_auth(None, Some("  env:pw  "), "cfg:pw"),
        "env:pw"
    );
    assert_eq!(resolve_proxy_auth(None, Some(""), "cfg:pw"), "");
    assert_eq!(resolve_proxy_auth(None, None, " cfg:pw "), "cfg:pw");
}

#[test]
fn allow_hosts_persists_at_machine_level_and_resolves_overrides() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
    let config = load(dir.path());
    assert_eq!(config.allow_hosts, "");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("allow_hosts"), "{text}");

    update(dir.path(), |config| {
        config.allow_hosts = "  api.vicanso.dev\n*.staging.vicanso.dev  ".into();
    })
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.allow_hosts, "api.vicanso.dev\n*.staging.vicanso.dev");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("allow_hosts ="), "{text}");

    update(dir.path(), |config| config.allow_hosts.clear()).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("allow_hosts"), "{text}");

    assert!(!resolve_strict_allow_hosts(false, None));
    assert!(!resolve_strict_allow_hosts(false, Some("0")));
    assert!(resolve_strict_allow_hosts(false, Some("1")));
    assert!(resolve_strict_allow_hosts(true, Some("0")));

    assert_eq!(
        resolve_allow_hosts(
            Some(" cli.vicanso.dev "),
            Some("env.vicanso.dev"),
            "cfg.vicanso.dev",
            true
        ),
        RuntimeAllowHosts {
            text: "cli.vicanso.dev".into(),
            strict: true,
            locked: true,
        }
    );
    assert_eq!(
        resolve_allow_hosts(None, Some("  env.vicanso.dev  "), "cfg.vicanso.dev", true),
        RuntimeAllowHosts {
            text: "env.vicanso.dev".into(),
            strict: true,
            locked: true,
        }
    );
    assert_eq!(
        resolve_allow_hosts(None, Some("   "), " cfg.vicanso.dev ", false),
        RuntimeAllowHosts {
            text: "cfg.vicanso.dev".into(),
            strict: false,
            locked: false,
        }
    );
}

#[test]
fn ssl_keylog_path_persists_at_machine_level_and_resolves_overrides() {
    let dir = Scratch::new();
    let config = load(dir.path());
    assert_eq!(config.ssl_keylog_path, "");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("ssl_keylog_path"), "{text}");

    update(dir.path(), |config| {
        config.ssl_keylog_path = "  /tmp/zniff-test.keys  ".into();
    })
    .unwrap();
    let config = load(dir.path());
    assert_eq!(config.ssl_keylog_path, "/tmp/zniff-test.keys");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("ssl_keylog_path ="), "{text}");

    update(dir.path(), |config| config.ssl_keylog_path.clear()).unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("ssl_keylog_path"), "{text}");

    assert_eq!(
        resolve_ssl_keylog(
            Some(" /cli/keys.log "),
            Some("/env/keys.log"),
            "/cfg/keys.log"
        ),
        RuntimeSslKeylog {
            path: "/cli/keys.log".into(),
            locked: true,
        }
    );
    assert_eq!(
        resolve_ssl_keylog(None, Some("  /env/keys.log  "), "/cfg/keys.log"),
        RuntimeSslKeylog {
            path: "/env/keys.log".into(),
            locked: true,
        }
    );
    assert_eq!(
        resolve_ssl_keylog(None, Some("   "), " /cfg/keys.log "),
        RuntimeSslKeylog {
            path: "/cfg/keys.log".into(),
            locked: false,
        }
    );
}

#[test]
fn external_ca_persists_normalized_and_omits_default_empty() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 9\n").unwrap();
    let cfg = load(dir.path());
    assert_eq!(cfg.external_ca, "");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("external_ca"), "{text}");

    update(dir.path(), |c| c.external_ca = "  Whistle ".into()).unwrap();
    let cfg = load(dir.path());
    assert_eq!(cfg.external_ca, "whistle");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("external_ca = \"whistle\""), "{text}");

    update(dir.path(), |c| c.external_ca = "unknown-tool".into()).unwrap();
    let cfg = load(dir.path());
    assert_eq!(cfg.external_ca, "");
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("external_ca"), "{text}");
}

#[test]
fn saved_profiles_export_import_and_merge_case_insensitively() {
    let p1 = SavedProfile {
        name: "Staging".into(),
        filter: "host:staging.test".into(),
        bypass_hosts: String::new(),
        rules: "delay staging.test/api 200ms".into(),
        upstream_proxy: String::new(),
        rules_enabled: true,
        breaks_enabled: false,
        show_tunnel_failures: true,
    };
    let p2 = SavedProfile {
        name: "Local".into(),
        filter: String::new(),
        bypass_hosts: "*.internal".into(),
        rules: String::new(),
        upstream_proxy: "127.0.0.1:9090".into(),
        rules_enabled: true,
        breaks_enabled: true,
        show_tunnel_failures: false,
    };
    let toml_text = export_profiles_toml(&[p1.clone(), p2.clone()]).unwrap();
    assert!(toml_text.contains("[[profiles]]"), "{toml_text}");
    let parsed = parse_profiles_toml(&toml_text).unwrap();
    assert_eq!(parsed, vec![p1.clone(), p2.clone()]);

    let single_toml = "name = \"staging\"\nfilter = \"host:new.staging.test\"\n";
    let single_parsed = parse_profiles_toml(single_toml).unwrap();
    assert_eq!(single_parsed.len(), 1);
    assert_eq!(single_parsed[0].name, "staging");

    let merged = merge_imported_profiles(&[p1, p2.clone()], &single_parsed, 16);
    assert_eq!(merged.len(), 2);
    assert_eq!(merged[0].name, "staging");
    assert_eq!(merged[0].filter, "host:new.staging.test");
    assert_eq!(merged[1], p2);

    assert!(parse_profiles_toml("").is_err());
    assert!(parse_profiles_toml("name = \"empty_only\"\n").is_err());
}

#[test]
fn window_size_defaults_cleanly_and_clamps_bounds() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert_eq!(initial.window_width, WINDOW_WIDTH_DEFAULT);
    assert_eq!(initial.window_height, WINDOW_HEIGHT_DEFAULT);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("window_width"), "{text}");
    assert!(!text.contains("window_height"), "{text}");

    update(dir.path(), |config| {
        config.window_width = 1440;
        config.window_height = 900;
    })
    .unwrap();
    let resized = load(dir.path());
    assert_eq!(resized.window_width, 1440);
    assert_eq!(resized.window_height, 900);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("window_width = 1440"), "{text}");
    assert!(text.contains("window_height = 900"), "{text}");

    update(dir.path(), |config| {
        config.window_width = 100;
        config.window_height = 99_999;
    })
    .unwrap();
    let clamped = load(dir.path());
    assert_eq!(clamped.window_width, WINDOW_WIDTH_MIN);
    assert_eq!(clamped.window_height, WINDOW_HEIGHT_MAX);

    update(dir.path(), |config| {
        config.window_x = Some(120);
        config.window_y = Some(80);
        config.window_display_id = Some("00ff11aa22bb33cc".into());
        config.window_mode = "Maximized".into();
    })
    .unwrap();
    let placed = load(dir.path());
    assert_eq!(placed.window_x, Some(120));
    assert_eq!(placed.window_y, Some(80));
    assert_eq!(
        placed.window_display_id.as_deref(),
        Some("00ff11aa22bb33cc")
    );
    assert_eq!(placed.window_mode, "maximized");
    assert_eq!(
        parse_window_display_id("00ff11aa22bb33cc"),
        Some(0x00ff_11aa_22bb_33cc)
    );

    update(dir.path(), |config| {
        config.window_display_id = Some("not-hex!".into());
        config.window_mode = "normal".into();
    })
    .unwrap();
    let cleaned = load(dir.path());
    assert_eq!(cleaned.window_display_id, None);
    assert_eq!(cleaned.window_mode, "");
}

#[test]
fn column_order_normalizes_zones_and_omits_default_order() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert!(initial.column_order.is_empty());
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("column_order"), "{text}");

    update(dir.path(), |config| {
        config.column_order = vec![
            "method".into(),
            "host".into(),
            "id".into(),
            "unknown".into(),
            "client_ip".into(),
            "status".into(),
        ];
    })
    .unwrap();
    let loaded = load(dir.path());
    assert_eq!(
        loaded.column_order,
        vec![
            "method",
            "id",
            "path",
            "host",
            "client_ip",
            "status",
            "gap",
            "elapsed",
            "size",
            "protocol",
        ]
    );
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("column_order"), "{text}");

    update(dir.path(), |config| {
        config.column_order = DEFAULT_COLUMN_ORDER.iter().map(|s| s.to_string()).collect();
    })
    .unwrap();
    let reset = load(dir.path());
    assert!(reset.column_order.is_empty());
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("column_order"), "{text}");
}

#[test]
fn folded_cards_defaults_empty_normalizes_and_omits_when_empty() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert!(initial.folded_cards.is_empty());
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("folded_cards"), "{text}");

    update(dir.path(), |config| {
        config.folded_cards = vec![
            "messages".into(),
            "query".into(),
            "RES_BODY".into(),
            "REQ_HEADERS".into(),
            "req_headers".into(),
            "diff".into(),
            "unknown".into(),
        ];
    })
    .unwrap();
    let loaded = load(dir.path());
    assert_eq!(
        loaded.folded_cards,
        vec!["req_headers", "query", "res_body", "messages"]
    );
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("folded_cards"), "{text}");

    update(dir.path(), |config| {
        config.folded_cards.clear();
    })
    .unwrap();
    let reset = load(dir.path());
    assert!(reset.folded_cards.is_empty());
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!text.contains("folded_cards"), "{text}");
}

#[test]
fn max_body_mb_roundtrip_defaults_and_clamping() {
    let dir = Scratch::new();
    let initial = load(dir.path());
    assert_eq!(initial.max_body_mb, DEFAULT_MAX_BODY_MB);
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap_or_default();
    assert!(!text.contains("max_body_mb"), "{text}");

    update(dir.path(), |config| {
        config.max_body_mb = 4;
    })
    .unwrap();
    let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(text.contains("max_body_mb = 4"), "{text}");
    assert_eq!(load(dir.path()).max_body_mb, 4);

    update(dir.path(), |config| {
        config.max_body_mb = 99;
    })
    .unwrap();
    assert_eq!(load(dir.path()).max_body_mb, MAX_BODY_MB);

    fs::write(dir.path().join("config.toml"), "max_body_mb = 0\n").unwrap();
    assert_eq!(load(dir.path()).max_body_mb, DEFAULT_MAX_BODY_MB);
    assert_eq!(clamp_max_body_mb(0), 1);
    assert_eq!(clamp_max_body_mb(24), 16);
}
