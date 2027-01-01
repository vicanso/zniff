use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;

use super::super::io::{TEST_DISK_READS, load_mode_ext_with_cache, update_mode_with_cache};
use super::super::*;
use super::Scratch;
use crate::present::DEFAULT_PORT;

#[test]
fn load_mode_ext_captures_broken_toml_syntax_error() {
    let dir = Scratch::new();
    fs::write(
        dir.path().join("config.toml"),
        "listen_port = \"unclosed string",
    )
    .unwrap();
    let (config, err) = load_mode_ext(dir.path(), false);
    assert_eq!(config.listen_port, DEFAULT_PORT);
    assert!(err.is_some());
    let err_msg = err.unwrap();
    assert!(
        err_msg.contains("TOML parse error") || err_msg.contains("invalid data"),
        "{err_msg}"
    );
    assert!(last_load_error_for(dir.path(), false).is_some());
    assert_eq!(
        take_last_load_error_for(dir.path(), false).as_deref(),
        Some(err_msg.as_str())
    );
    assert!(last_load_error_for(dir.path(), false).is_none());
}

#[test]
fn update_mode_preserves_broken_file_without_clobbering() {
    let dir = Scratch::new();
    let broken_content = "listen_port = \"broken string\n";
    fs::write(dir.path().join("config.toml"), broken_content).unwrap();

    let res = update_mode(dir.path(), false, |cfg| cfg.listen_port = 8899);
    assert!(res.is_err());
    assert_eq!(res.unwrap_err().kind(), ErrorKind::InvalidData);

    let file_after = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert_eq!(file_after, broken_content);
}

#[test]
fn load_mode_ext_clears_error_on_valid_config() {
    let dir = Scratch::new();
    fs::write(dir.path().join("config.toml"), "listen_port = 8899\n").unwrap();
    let (config, err) = load_mode_ext(dir.path(), false);
    assert_eq!(config.listen_port, 8899);
    assert!(err.is_none());
    assert!(last_load_error_for(dir.path(), false).is_none());
}

#[test]
fn active_profile_persists_only_unsaved_overrides_including_empty_clear() {
    let dir = Scratch::new();
    let preset = SavedProfile {
        name: "test".into(),
        filter: "host:api.example.com".into(),
        bypass_hosts: String::new(),
        rules: "delay api.example.com/* 100ms".into(),
        upstream_proxy: String::new(),
        rules_enabled: true,
        breaks_enabled: true,
        show_tunnel_failures: false,
    };
    update(dir.path(), |config| {
        config.saved_profiles = vec![preset.clone()];
        config.active_profile = "test".into();
        config.filter = preset.filter.clone();
        config.rules = preset.rules.clone();
    })
    .unwrap();

    // User temporarily clears `filter` without clicking Save yet.
    update(dir.path(), |config| {
        config.filter.clear();
        config.breaks_enabled = false;
    })
    .unwrap();

    let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    let before_tables = raw_toml.split("[[").next().unwrap();
    assert!(
        before_tables.contains("active_profile = \"test\""),
        "{raw_toml}"
    );
    assert!(before_tables.contains("filter = \"\""), "{raw_toml}");
    assert!(
        before_tables.contains("breaks_enabled = false"),
        "{raw_toml}"
    );
    assert!(!before_tables.contains("\nrules ="), "{raw_toml}");

    let draft_loaded = load(dir.path());
    assert_eq!(draft_loaded.active_profile, "test");
    assert_eq!(draft_loaded.filter, "");
    assert_eq!(draft_loaded.rules, preset.rules);
    assert!(!draft_loaded.breaks_enabled);

    // User clicks Save to commit the changes into `test`.
    update(dir.path(), |config| {
        config.saved_profiles[0].filter.clear();
        config.saved_profiles[0].breaks_enabled = false;
    })
    .unwrap();

    let saved_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    let saved_top = saved_toml.split("[[").next().unwrap();
    assert!(
        saved_top.contains("active_profile = \"test\""),
        "{saved_toml}"
    );
    assert!(!saved_top.contains("filter ="), "{saved_toml}");
    assert!(!saved_top.contains("breaks_enabled ="), "{saved_toml}");
}

#[test]
fn deleting_active_profile_clears_reference_and_keeps_live_setup() {
    let dir = Scratch::new();
    let preset = SavedProfile {
        name: "test".into(),
        filter: "host:a.test".into(),
        bypass_hosts: String::new(),
        rules: "break a.test /api".into(),
        upstream_proxy: String::new(),
        rules_enabled: true,
        breaks_enabled: true,
        show_tunnel_failures: false,
    };
    update(dir.path(), |config| {
        config.saved_profiles = vec![preset.clone()];
        config.active_profile = "test".into();
        config.filter = preset.filter.clone();
        config.rules = preset.rules.clone();
    })
    .unwrap();

    update(dir.path(), |config| {
        config.saved_profiles.clear();
    })
    .unwrap();

    let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!raw_toml.contains("active_profile"), "{raw_toml}");
    assert!(raw_toml.contains("filter = \"host:a.test\""), "{raw_toml}");
    assert!(
        raw_toml.contains("rules = \"break a.test /api\""),
        "{raw_toml}"
    );

    let reloaded = load(dir.path());
    assert!(reloaded.active_profile.is_empty());
    assert_eq!(reloaded.filter, "host:a.test");
    assert_eq!(reloaded.rules, "break a.test /api");
}

#[test]
fn clamp_saved_profiles_trims_fields_and_deduplicates_default_name() {
    let dir = Scratch::new();
    update(dir.path(), |config| {
        config.saved_profiles = vec![
            SavedProfile {
                name: "   ".into(),
                filter: "  host:first.test  ".into(),
                bypass_hosts: "  a.internal  ".into(),
                rules: "  cors first.test  ".into(),
                upstream_proxy: "  127.0.0.1:7890  ".into(),
                rules_enabled: true,
                breaks_enabled: true,
                show_tunnel_failures: false,
            },
            SavedProfile {
                name: String::new(),
                filter: "host:duplicate-empty-name.test".into(),
                bypass_hosts: String::new(),
                rules: String::new(),
                upstream_proxy: String::new(),
                rules_enabled: true,
                breaks_enabled: true,
                show_tunnel_failures: false,
            },
            SavedProfile {
                name: "配置".into(),
                filter: "host:explicit-default-name.test".into(),
                bypass_hosts: String::new(),
                rules: String::new(),
                upstream_proxy: String::new(),
                rules_enabled: true,
                breaks_enabled: true,
                show_tunnel_failures: false,
            },
        ];
    })
    .unwrap();

    let reloaded = load(dir.path());
    assert_eq!(reloaded.saved_profiles.len(), 1);
    let p = &reloaded.saved_profiles[0];
    assert_eq!(p.name, "配置");
    assert_eq!(p.filter, "host:first.test");
    assert_eq!(p.bypass_hosts, "a.internal");
    assert_eq!(p.rules, "cors first.test");
    assert_eq!(p.upstream_proxy, "127.0.0.1:7890");
}

#[test]
fn redact_strict_persists_when_true_and_omits_default_false() {
    let dir = Scratch::new();
    assert!(!load(dir.path()).redact_strict);

    update(dir.path(), |config| {
        config.redact_export = true;
        config.redact_strict = true;
        config.redact_fields = "phone, id_card".into();
    })
    .unwrap();

    let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(raw_toml.contains("redact_strict = true"), "{raw_toml}");

    let reloaded = load(dir.path());
    assert!(reloaded.redact_export);
    assert!(reloaded.redact_strict);
    assert_eq!(reloaded.redact_fields, "phone, id_card");

    update(dir.path(), |config| {
        config.redact_strict = false;
    })
    .unwrap();
    let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!raw_toml.contains("redact_strict"), "{raw_toml}");
    assert!(!load(dir.path()).redact_strict);
}

#[test]
fn backup_and_reset_preserves_broken_toml_and_clears_load_error() {
    let dir = Scratch::new();
    let broken_body = "listen_port = \"not-a-port\"\n# keep user notes\n";
    fs::write(dir.path().join("config.toml"), broken_body).unwrap();

    let (cfg, broken_err) = load_mode_ext(dir.path(), false);
    assert_eq!(cfg.listen_port, 8877);
    assert!(broken_err.is_some());
    assert!(last_load_error_for(dir.path(), false).is_some());

    // Subsequent saves fail loudly without clobbering the user's broken file
    let err = update_mode(dir.path(), false, |c| c.filter = "host:api.test".into())
        .expect_err("broken config must refuse silent overwrite");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        fs::read_to_string(dir.path().join("config.toml")).unwrap(),
        broken_body
    );

    // Backup & reset moves the broken file to config.toml.broken and restores saving
    let mut reset_cfg = Config::default_for(false);
    reset_cfg.filter = "host:recovered.test".into();
    let backup = backup_and_reset_mode(dir.path(), false, &reset_cfg).unwrap();
    assert_eq!(backup, dir.path().join("config.toml.broken"));
    assert_eq!(fs::read_to_string(&backup).unwrap(), broken_body);
    assert!(last_load_error_for(dir.path(), false).is_none());

    let reloaded = load_mode(dir.path(), false);
    assert_eq!(reloaded.filter, "host:recovered.test");

    // Subsequent saves succeed again
    update_mode(dir.path(), false, |c| c.listen_port = 9090).unwrap();
    assert_eq!(load_mode(dir.path(), false).listen_port, 9090);
}

#[test]
fn rule_groups_roundtrip_sanitize_and_upsert() {
    let dir = Scratch::new();
    assert!(load(dir.path()).rule_groups.is_empty());

    update(dir.path(), |config| {
        let next = upsert_rule_group(
            &config.rule_groups,
            " Staging ",
            "cors api.vicanso.dev\n",
            true,
        );
        let next = upsert_rule_group(
            &next,
            "MockAuth",
            "header api.vicanso.dev req set X-Auth ok",
            false,
        );
        config.rule_groups = next;
    })
    .unwrap();

    let reloaded = load(dir.path());
    assert_eq!(reloaded.rule_groups.len(), 2);
    assert_eq!(reloaded.rule_groups[0].name, "Staging");
    assert!(reloaded.rule_groups[0].enabled);
    assert_eq!(reloaded.rule_groups[0].rules, "cors api.vicanso.dev");
    assert_eq!(reloaded.rule_groups[1].name, "MockAuth");
    assert!(!reloaded.rule_groups[1].enabled);

    // Case-insensitive upsert replaces in place instead of creating duplicate
    let updated = upsert_rule_group(
        &reloaded.rule_groups,
        "staging",
        "block test.vicanso.dev",
        false,
    );
    assert_eq!(updated.len(), 2);
    assert_eq!(updated[0].rules, "block test.vicanso.dev");
    assert!(!updated[0].enabled);

    // Sanitize drops blanks, dedupes case-insensitively, and enforces cap
    let mut noisy = vec![
        RuleGroup {
            name: "".into(),
            enabled: true,
            rules: "x".into(),
        },
        RuleGroup {
            name: "Alpha".into(),
            enabled: true,
            rules: "r1".into(),
        },
        RuleGroup {
            name: "alpha".into(),
            enabled: false,
            rules: "r2".into(),
        },
    ];
    for i in 0..(RULE_GROUP_CAP + 5) {
        noisy.push(RuleGroup {
            name: format!("Group-{i}"),
            enabled: true,
            rules: String::new(),
        });
    }
    let cleaned = sanitize_rule_groups(noisy);
    assert_eq!(cleaned.len(), RULE_GROUP_CAP);
    assert_eq!(cleaned[0].name, "Alpha");
    assert!(cleaned[0].enabled);
}

#[test]
fn compose_history_roundtrip_and_cap_20() {
    let dir = Scratch::new();
    assert!(load(dir.path()).compose_history.is_empty());

    let mut items = Vec::new();
    for i in 0..25 {
        items.push(ComposeHistoryItem {
            method: "post".into(),
            url: format!("https://api.vicanso.dev/items/{i}"),
            headers: "Accept: application/json".into(),
            body: format!("{{\"i\":{i}}}"),
        });
    }
    // Duplicate + blank URL + whitespace method should be cleaned and capped at 20
    items.insert(
        0,
        ComposeHistoryItem {
            method: " ".into(),
            url: "   ".into(),
            headers: String::new(),
            body: String::new(),
        },
    );
    items.push(items[1].clone());

    update(dir.path(), |config| {
        config.compose_history = sanitize_compose_history(items);
    })
    .unwrap();

    let reloaded = load(dir.path());
    assert_eq!(reloaded.compose_history.len(), COMPOSE_HISTORY_CAP);
    assert_eq!(reloaded.compose_history[0].method, "post");
    assert_eq!(
        reloaded.compose_history[0].url,
        "https://api.vicanso.dev/items/0"
    );
    assert_eq!(
        reloaded.compose_history[19].url,
        "https://api.vicanso.dev/items/19"
    );

    update(dir.path(), |config| {
        config.compose_history.clear();
    })
    .unwrap();
    let raw_toml = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(!raw_toml.contains("compose_history"), "{raw_toml}");
    assert!(load(dir.path()).compose_history.is_empty());
}

#[test]
fn watch_rules_roundtrip_and_sanitize() {
    let dir = Scratch::new();
    update(dir.path(), |config| {
        config.watch_rules = vec![
            WatchRule {
                name: "  API 5xx ".into(),
                filter: " status:5xx host:api.vicanso.dev ".into(),
                enabled: true,
                auto_pin: true,
                auto_color: Some(" 红色 ".into()),
                auto_comment: "  [oncall] ".into(),
                webhook_url: " HTTP://127.0.0.1:9100/watch ".into(),
            },
            WatchRule {
                name: "bad webhook + color".into(),
                filter: "host:auth.vicanso.dev".into(),
                enabled: true,
                auto_pin: false,
                auto_color: Some("teal".into()),
                auto_comment: "keep".into(),
                webhook_url: "https://remote.vicanso.dev/exfil".into(),
            },
            WatchRule {
                name: "dup".into(),
                filter: "STATUS:5XX HOST:API.VICANSO.DEV".into(),
                enabled: false,
                ..Default::default()
            },
            WatchRule {
                name: "empty".into(),
                filter: "   ".into(),
                enabled: true,
                ..Default::default()
            },
        ];
    })
    .unwrap();
    let reloaded = load(dir.path());
    assert_eq!(reloaded.watch_rules.len(), 2);
    assert_eq!(reloaded.watch_rules[0].name, "API 5xx");
    assert_eq!(
        reloaded.watch_rules[0].filter,
        "status:5xx host:api.vicanso.dev"
    );
    assert!(reloaded.watch_rules[0].enabled);
    assert!(reloaded.watch_rules[0].auto_pin);
    assert_eq!(reloaded.watch_rules[0].auto_color.as_deref(), Some("red"));
    assert_eq!(reloaded.watch_rules[0].auto_comment, "[oncall]");
    assert_eq!(
        reloaded.watch_rules[0].webhook_url,
        "http://127.0.0.1:9100/watch"
    );

    assert_eq!(reloaded.watch_rules[1].auto_color, None);
    assert_eq!(reloaded.watch_rules[1].auto_comment, "keep");
    assert_eq!(reloaded.watch_rules[1].webhook_url, "");

    // Legacy TOML entries lacking action fields deserialize with defaults enabled.
    let legacy_dir = Scratch::new();
    fs::write(
        legacy_dir.path().join("config.toml"),
        "[[watch_rules]]\nname = \"Legacy\"\nfilter = \"host:old.vicanso.dev\"\n",
    )
    .unwrap();
    let legacy = load(legacy_dir.path());
    assert_eq!(legacy.watch_rules.len(), 1);
    assert!(legacy.watch_rules[0].enabled);
    assert!(!legacy.watch_rules[0].auto_pin);
    assert_eq!(legacy.watch_rules[0].auto_color, None);
    assert!(legacy.watch_rules[0].auto_comment.is_empty());
    assert!(legacy.watch_rules[0].webhook_url.is_empty());
}

#[test]
fn onboarding_strip_dismissed_defaults_false_and_roundtrips() {
    let dir = Scratch::new();
    assert!(!load(dir.path()).onboarding_strip_dismissed);
    update(dir.path(), |cfg| cfg.onboarding_strip_dismissed = true).unwrap();
    assert!(load(dir.path()).onboarding_strip_dismissed);
}

#[test]
fn active_layout_and_pane_sizes_roundtrip_and_sanitize() {
    let dir = Scratch::new();

    update(dir.path(), |cfg| {
        cfg.active_layout = "  focus.tsx ".to_string();
        let mut panes = BTreeMap::new();
        panes.insert("root[0]".to_string(), 40);
        panes.insert("root[1]".to_string(), 9999);
        panes.insert("  ".to_string(), 300);
        cfg.layout_pane_sizes.insert("focus".to_string(), panes);

        let mut invalid = BTreeMap::new();
        invalid.insert("root[0]".to_string(), 240);
        cfg.layout_pane_sizes.insert("../bad".to_string(), invalid);
        cfg.layout_pane_sizes.insert(
            "split".to_string(),
            BTreeMap::from([("root[0]".to_string(), 250)]),
        );
    })
    .unwrap();

    let reloaded = load(dir.path());
    assert_eq!(reloaded.active_layout, "focus");
    assert_eq!(reloaded.layout_pane_sizes.len(), 1);
    let focus = reloaded
        .layout_pane_sizes
        .get("focus")
        .expect("focus panes");
    assert_eq!(focus.get("root[0]"), Some(&LAYOUT_PANE_SIZE_MIN));
    assert_eq!(focus.get("root[1]"), Some(&LAYOUT_PANE_SIZE_MAX));
    assert!(!focus.contains_key("  "));

    assert_eq!(sanitize_layout_id_pref("../escape"), "");
    assert_eq!(sanitize_layout_id_pref("split"), "");
    assert_eq!(sanitize_layout_id_pref("top_bottom"), "");
}

#[test]
fn scripts_roundtrip_and_legacy_script_hooks_ignored_in_toml() {
    let dir = Scratch::new();
    assert!(load(dir.path()).scripts.is_empty());

    update(dir.path(), |cfg| {
        cfg.scripts = vec![
            crate::script_spec::ScriptConfig {
                id: "biz-crypto".into(),
                enabled: true,
                vars: BTreeMap::from([("env".into(), "staging".into())]),
            },
            crate::script_spec::ScriptConfig {
                id: "paused-script".into(),
                enabled: false,
                vars: BTreeMap::new(),
            },
        ];
    })
    .unwrap();

    let saved_toml = fs::read_to_string(config_path_for(dir.path(), false)).unwrap();
    assert!(saved_toml.contains("[[scripts]]"));
    assert!(!saved_toml.contains("script_hooks"));
    assert!(!saved_toml.contains("stages"));
    assert!(!saved_toml.contains("match ="));

    let reloaded = load(dir.path());
    assert_eq!(reloaded.scripts.len(), 2);
    assert_eq!(reloaded.scripts[0].id, "biz-crypto");
    assert!(reloaded.scripts[0].enabled);
    assert_eq!(
        reloaded.scripts[0].vars.get("env").map(String::as_str),
        Some("staging")
    );
    assert_eq!(reloaded.scripts[1].id, "paused-script");
    assert!(!reloaded.scripts[1].enabled);

    // Legacy `[[script_hooks]]` and deprecated `match`/`stages` inside `[[scripts]]`
    // must be silently ignored on read and never re-serialized on write.
    let legacy_toml = r#"
listen_port = 8877

[[script_hooks]]
id = "old-hook"
name = "Old Hook"
script = "old-hook.tsx"
stages = ["request", "preview"]
timeout_ms = 120

[[scripts]]
id = "api-inspector"
match = "api.vicanso.dev/v1"
stages = ["preview"]

[scripts.vars]
region = "cn"
"#;
    let legacy_dir = Scratch::new();
    fs::write(config_path_for(legacy_dir.path(), false), legacy_toml).unwrap();
    let (legacy_loaded, load_err) = load_mode_ext(legacy_dir.path(), false);
    assert!(load_err.is_none(), "{load_err:?}");
    assert_eq!(legacy_loaded.scripts.len(), 1);
    assert_eq!(legacy_loaded.scripts[0].id, "api-inspector");
    assert!(legacy_loaded.scripts[0].enabled);
    assert_eq!(
        legacy_loaded.scripts[0]
            .vars
            .get("region")
            .map(String::as_str),
        Some("cn")
    );

    update_mode(legacy_dir.path(), false, |_| {}).unwrap();
    let rewritten = fs::read_to_string(config_path_for(legacy_dir.path(), false)).unwrap();
    assert!(!rewritten.contains("script_hooks"));
    assert!(!rewritten.contains("stages"));
    assert!(!rewritten.contains("match"));
}

#[test]
fn proxy_timeouts_roundtrip_defaults_and_sanitization() {
    let dir = Scratch::new();
    let def = ProxyTimeouts::default();
    assert!(def.is_default());
    assert_eq!(def.connect_secs, 20);
    assert_eq!(def.response_header_secs, 0);
    assert_eq!(def.idle_secs, 45);
    assert_eq!(def.relay_secs, 5);
    assert!(def.response_header_timeout().is_none());

    // Default timeouts are omitted from TOML output.
    update_mode(dir.path(), false, |cfg| cfg.timeouts = def).unwrap();
    let raw_default = fs::read_to_string(config_path_for(dir.path(), false)).unwrap();
    assert!(!raw_default.contains("[timeouts]"), "{raw_default}");

    // Non-default values round-trip and clamp out-of-range values on load.
    let custom = ProxyTimeouts {
        connect_secs: 35,
        response_header_secs: 12,
        idle_secs: 120,
        relay_secs: 15,
    };
    update_mode(dir.path(), false, |cfg| cfg.timeouts = custom).unwrap();
    let loaded = load_mode(dir.path(), false);
    assert_eq!(loaded.timeouts, custom);
    assert_eq!(
        loaded.timeouts.response_header_timeout(),
        Some(std::time::Duration::from_secs(12))
    );

    let clamped = ProxyTimeouts {
        connect_secs: 0,
        response_header_secs: 99_999,
        idle_secs: 0,
        relay_secs: 999,
    }
    .sanitized();
    assert_eq!(clamped.connect_secs, 1);
    assert_eq!(clamped.response_header_secs, MAX_PROXY_TIMEOUT_SECS);
    assert_eq!(clamped.idle_secs, 1);
    assert_eq!(clamped.relay_secs, MAX_RELAY_TIMEOUT_SECS);
    assert_eq!(ProxyTimeouts::parse_secs("0", 0, 3600), Some(0));
    assert_eq!(ProxyTimeouts::parse_secs("0", 1, 3600), None);
    assert_eq!(ProxyTimeouts::parse_secs("45", 1, 3600), Some(45));
    assert_eq!(ProxyTimeouts::parse_secs("abc", 1, 3600), None);
}

#[test]
fn metadata_cache_skips_redundant_reads_and_remove_legacy_only_runs_when_missing() {
    let dir = Scratch::new();
    let legacy_sentinel = dir.path().join("listen-port");
    fs::write(&legacy_sentinel, "8123\n").unwrap();

    TEST_DISK_READS.with(|c| c.set(0));
    let (first, err) = load_mode_ext_with_cache(dir.path(), false, true);
    assert!(err.is_none());
    assert_eq!(first.listen_port, 8123);
    assert!(
        !legacy_sentinel.exists(),
        "initial missing load migrates and removes legacy"
    );
    assert_eq!(TEST_DISK_READS.with(|c| c.get()), 1);

    // store_unlocked from Read::Missing populated the cache -> repeat loads do 0 disk TOML reads.
    for _ in 0..5 {
        let (again, err) = load_mode_ext_with_cache(dir.path(), false, true);
        assert!(err.is_none());
        assert_eq!(again.listen_port, 8123);
    }
    assert_eq!(TEST_DISK_READS.with(|c| c.get()), 1);

    // Saving while config.toml already exists updates cache without touching legacy files.
    fs::write(&legacy_sentinel, "stale\n").unwrap();
    update_mode_with_cache(dir.path(), false, true, |cfg| cfg.listen_port = 9191).unwrap();
    assert!(
        legacy_sentinel.exists(),
        "update_mode on existing config.toml must not issue remove_legacy syscalls"
    );
    let (after_update, _) = load_mode_ext_with_cache(dir.path(), false, true);
    assert_eq!(after_update.listen_port, 9191);
    assert_eq!(TEST_DISK_READS.with(|c| c.get()), 1);

    // External write changing length invalidates cache and reloads cleanly.
    fs::write(
        dir.path().join("config.toml"),
        "listen_port = 9292\n# external edit with changed size\n",
    )
    .unwrap();
    let (reloaded, _) = load_mode_ext_with_cache(dir.path(), false, true);
    assert_eq!(reloaded.listen_port, 9292);
    assert_eq!(TEST_DISK_READS.with(|c| c.get()), 2);

    // Same-dir load without cache (test mode default) also sees direct broken write cleanly.
    fs::write(dir.path().join("config.toml"), "listen_port = \"broken\n").unwrap();
    let (_, broken_err) = load_mode_ext_with_cache(dir.path(), false, true);
    assert!(broken_err.is_some());
    assert_eq!(TEST_DISK_READS.with(|c| c.get()), 3);
}
