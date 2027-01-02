use super::check::*;
use super::install::*;
use super::*;

#[cfg(target_os = "macos")]
#[test]
fn the_sweep_identifier_matches_macos_app_script() {
    let script = include_str!("../../scripts/macos-app.sh");
    assert!(script.contains(&format!("<string>{BUNDLE_ID}</string>")));
}

#[cfg(target_os = "macos")]
#[test]
fn mount_point_comes_out_of_hdiutil_plist_output() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>system-entities</key><array>
  <dict>
    <key>content-hint</key><string>GUID_partition_scheme</string>
    <key>dev-entry</key><string>/dev/disk5</string>
  </dict>
  <dict>
    <key>content-hint</key><string>Apple_HFS</string>
    <key>dev-entry</key><string>/dev/disk5s1</string>
    <key>mount-point</key>
    <string>/Volumes/zniff Installer</string>
  </dict>
</array></dict></plist>"#;
    assert_eq!(
        mount_point_from_plist(xml),
        Some(PathBuf::from("/Volumes/zniff Installer"))
    );
    assert_eq!(mount_point_from_plist("<plist></plist>"), None);
}

#[cfg(target_os = "macos")]
#[test]
fn bundle_root_is_the_app_directory_or_nothing() {
    assert_eq!(
        bundle_root_of(Path::new("/Applications/zniff.app/Contents/MacOS/zniff")),
        Some(PathBuf::from("/Applications/zniff.app"))
    );
    assert_eq!(
        bundle_root_of(Path::new("/Users/x/proj/target/debug/zniff")),
        None
    );
}

#[cfg(target_os = "macos")]
fn fixture_dmg(dir: &Path, id: &str, marker: &[u8], volname: &str) -> PathBuf {
    let contents = dir.join("payload").join(BUNDLE_NAME).join("Contents");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    fs::write(contents.join("MacOS/zniff"), marker).unwrap();
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>{id}</string>
</dict></plist>
"#
        ),
    )
    .unwrap();
    let dmg = dir.join("update.dmg");
    let created = Command::new("hdiutil")
        .args(["create", "-srcfolder"])
        .arg(dir.join("payload").as_os_str())
        .args(["-volname", volname, "-format", "UDZO", "-quiet"])
        .arg(dmg.as_os_str())
        .output()
        .unwrap();
    assert!(created.status.success(), "hdiutil create failed");
    dmg
}

#[cfg(target_os = "macos")]
fn fixture_target(dir: &Path) -> PathBuf {
    let target = dir.join("Applications").join(BUNDLE_NAME);
    fs::create_dir_all(target.join("Contents/MacOS")).unwrap();
    fs::write(target.join("Contents/MacOS/zniff"), b"old build").unwrap();
    target
}

#[cfg(target_os = "macos")]
fn asides() -> Vec<PathBuf> {
    let prefix = format!("zniff-previous-{}-", process::id());
    fs::read_dir(env::temp_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
        .collect()
}

#[cfg(target_os = "macos")]
#[test]
fn in_place_install_swaps_the_bundle_and_detaches() {
    let dir = env::temp_dir().join(format!("zniff-inplace-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let volname = "zniff-inplace-test";
    let dmg = fixture_dmg(&dir, BUNDLE_ID, b"new build", volname);
    let target = fixture_target(&dir);

    install_over(&target, &dmg).expect("in-place install");

    assert_eq!(
        fs::read(target.join("Contents/MacOS/zniff")).unwrap(),
        b"new build"
    );
    assert!(
        !Path::new("/Volumes").join(volname).exists(),
        "the volume must be detached"
    );
    assert!(
        !dmg.exists(),
        "downloaded dmg must be removed after successful in-place install"
    );
    let parked = asides();
    assert!(
        parked
            .iter()
            .any(|p| fs::read(p.join("Contents/MacOS/zniff"))
                .is_ok_and(|bytes| bytes == b"old build")),
        "the old bundle must survive in temp"
    );
    for p in parked {
        let _ = fs::remove_dir_all(p);
    }
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[test]
fn a_foreign_bundle_is_refused_before_anything_moves() {
    let dir = env::temp_dir().join(format!("zniff-foreign-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let volname = "zniff-foreign-test";
    let dmg = fixture_dmg(&dir, "com.example.stranger", b"impostor", volname);
    let target = fixture_target(&dir);

    let refused = install_over(&target, &dmg);

    assert!(refused.is_err(), "a foreign identifier must be refused");
    assert_eq!(
        fs::read(target.join("Contents/MacOS/zniff")).unwrap(),
        b"old build",
        "the standing install must be untouched"
    );
    assert!(
        !Path::new("/Volumes").join(volname).exists(),
        "the volume must be detached even on refusal"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_download_url_targets_github_only() {
    let tag = "v0.3.2";
    let name = "zniff-macos-universal.dmg";
    assert_eq!(
        release_download_url(tag, name),
        "https://github.com/vicanso/zniff/releases/download/v0.3.2/zniff-macos-universal.dmg"
    );
}

#[test]
fn asset_name_maps_all_supported_os_and_arch_pairs() {
    assert_eq!(
        asset_name_for("macos", "aarch64"),
        Some("zniff-macos-universal.dmg")
    );
    assert_eq!(
        asset_name_for("macos", "x86_64"),
        Some("zniff-macos-universal.dmg")
    );
    assert_eq!(
        asset_name_for("linux", "x86_64"),
        Some("zniff-linux-x86_64.tar.gz")
    );
    assert_eq!(
        asset_name_for("linux", "aarch64"),
        Some("zniff-linux-aarch64.tar.gz")
    );
    assert_eq!(
        asset_name_for("windows", "x86_64"),
        Some("zniff-windows-x86_64.zip")
    );
    assert_eq!(
        asset_name_for("windows", "aarch64"),
        Some("zniff-windows-aarch64.zip")
    );
    assert_eq!(asset_name_for("freebsd", "x86_64"), None);
}

#[test]
fn find_unpacked_binary_handles_nsh_package_and_legacy_layouts() {
    let dir = env::temp_dir().join(format!("zniff-unpack-layout-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);

    let nsh_dir = dir.join("nsh-layout").join("zniff");
    fs::create_dir_all(&nsh_dir).unwrap();
    let nsh_bin = nsh_dir.join("zniff");
    fs::write(&nsh_bin, b"nsh").unwrap();
    assert_eq!(
        find_unpacked_binary(
            dir.join("nsh-layout").as_path(),
            "zniff",
            Some("zniff-linux-x86_64")
        ),
        Some(nsh_bin)
    );

    let legacy_dir = dir.join("legacy-layout").join("zniff-windows-x86_64");
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_exe = legacy_dir.join("zniff.exe");
    fs::write(&legacy_exe, b"legacy").unwrap();
    assert_eq!(
        find_unpacked_binary(
            dir.join("legacy-layout").as_path(),
            "zniff.exe",
            Some("zniff-windows-x86_64")
        ),
        Some(legacy_exe)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn format_error_chain_includes_nested_sources() {
    #[derive(Debug)]
    struct Outer(std::io::Error);
    impl std::fmt::Display for Outer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("error reading a body from connection")
        }
    }
    impl std::error::Error for Outer {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }
    let err = Outer(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "unexpected eof",
    ));
    assert_eq!(
        format_error_chain(&err),
        "error reading a body from connection: unexpected eof"
    );
}

#[test]
fn resolve_updater_proxy_prefers_config_then_https_env_and_skips_socks() {
    assert_eq!(
        resolve_updater_proxy(
            "http://127.0.0.1:7890",
            8878,
            &[Some("http://127.0.0.1:9000")]
        ),
        Some(("127.0.0.1".into(), 7890, None))
    );
    assert_eq!(
        resolve_updater_proxy(
            "",
            8878,
            &[
                Some("socks5://127.0.0.1:1080"),
                Some("http://127.0.0.1:7890")
            ]
        ),
        Some(("127.0.0.1".into(), 7890, None))
    );
    assert_eq!(
        resolve_updater_proxy("", 8878, &[Some("http://127.0.0.1:8878")]),
        None
    );
}

#[test]
fn fetch_asset_bytes_retries_truncated_body_and_uses_keepalive() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let attempts = std::sync::Arc::new(AtomicUsize::new(0));
    let attempts_srv = attempts.clone();

    let server = std::thread::spawn(move || {
        for i in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut req_buf = [0u8; 2048];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&req_buf[..n]).to_ascii_lowercase();
            assert!(
                !req.contains("connection: close"),
                "updater must not force Connection: close (attempt {i})"
            );
            attempts_srv.fetch_add(1, Ordering::SeqCst);
            if i == 0 {
                // Truncated body: Content-Length 12 but send only 5 bytes and drop.
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\nhello");
            } else {
                let _ =
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\nhello world!");
            }
            let _ = stream.flush();
        }
    });

    let url = format!("http://{addr}/zniff.dmg");
    let mut last_progress = (0, 0);
    let bytes = fetch_asset_bytes_from_url(&url, |r, t| last_progress = (r, t))
        .expect("retry should recover full body");
    server.join().expect("server thread");

    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(bytes, b"hello world!");
    assert_eq!(last_progress, (12, 12));
}

#[test]
fn version_compare_is_numeric_per_segment() {
    assert!(is_newer("v0.1.2", "0.1.1"));
    assert!(is_newer("v0.2.0", "0.1.9"));
    assert!(is_newer("v1.0.0", "0.9.9"));
    assert!(!is_newer("v0.1.1", "0.1.1"));
    assert!(!is_newer("v0.1.0", "0.1.1"));
    assert!(is_newer("v0.1.1.1", "0.1.1"));
    assert!(!is_newer("v0.1.1", "0.1.1.0"));
    assert!(!is_newer("nightly", "0.1.1"));
}

#[test]
fn json_fields_come_from_the_top_level_not_the_notes() {
    let body = r#"{"url":"x","html_url":"https://github.com/vicanso/zniff/releases/tag/v0.1.2","id":1,"tag_name":"v0.1.2","body":"notes mentioning \"tag_name\": \"v9.9.9\" in text"}"#;
    assert_eq!(json_str_field(body, "tag_name").as_deref(), Some("v0.1.2"));
    assert_eq!(
        json_str_field(body, "html_url").as_deref(),
        Some("https://github.com/vicanso/zniff/releases/tag/v0.1.2")
    );
    assert_eq!(
        json_str_field(body, "body").as_deref(),
        Some("notes mentioning \"tag_name\": \"v9.9.9\" in text")
    );
    assert_eq!(json_str_field(body, "missing"), None);
}

#[test]
fn skipped_release_notes_are_stitched_newest_first() {
    let list = r###"[
        {"tag_name":"v0.1.3","body":"## [0.1.3](c) - d\n\n- newest"},
        {"tag_name":"nightly","body":"Rolling build"},
        {"tag_name":"v0.1.2","body":"hand-written notes\r\n"},
        {"tag_name":"v0.1.1","body":"## [0.1.1](c) - d\n\n- current"}
    ]"###;
    let combined = notes_through(list, "0.1.1", "v0.1.3", "## [0.1.3](c) - d\n\n- newest");
    assert_eq!(
        combined,
        "## [0.1.3](c) - d\n\n- newest\n\n## v0.1.2\n\nhand-written notes"
    );
}

#[test]
fn check_file_tracks_cadence_nudge_and_ignore() {
    let dir = env::temp_dir().join(format!("zniff-update-check-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    let t0 = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    assert!(auto_check_due_in(&dir, t0));

    record_outcome_in(
        &dir,
        t0,
        &UpdateCheck::Newer {
            version: "v0.2.0".into(),
            notes: "- fast".into(),
        },
    );
    assert!(!auto_check_due_in(&dir, t0 + Duration::from_secs(3600)));
    assert!(auto_check_due_in(&dir, t0 + AUTO_CHECK_EVERY));
    assert_eq!(nudge_in(&dir, "0.1.0").as_deref(), Some("v0.2.0"));
    assert_eq!(nudge_in(&dir, "0.2.0"), None);

    ignore_in(&dir, "v0.2.0");
    assert_eq!(nudge_in(&dir, "0.1.0"), None);
    assert_eq!(ignored_in(&dir, "0.1.0").as_deref(), Some("v0.2.0"));
    assert_eq!(ignored_in(&dir, "0.2.0"), None);

    unignore_in(&dir);
    assert_eq!(nudge_in(&dir, "0.1.0").as_deref(), Some("v0.2.0"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn checksum_and_url_helpers_handle_redirects_and_sha256() {
    let dir = env::temp_dir().join(format!("zniff-sha256-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sample.bin");
    fs::write(&file, b"hello zniff").unwrap();
    let hash = file_sha256(&file).unwrap();
    let sums = format!("{hash}  zniff-macos-universal.dmg\n");
    assert_eq!(
        parse_checksum_line(&sums, "zniff-macos-universal.dmg").as_deref(),
        Some(hash.as_str())
    );

    let base = parse_url("https://github.com/vicanso/zniff/releases/download/v0.1.0/a.dmg")
        .expect("valid url");
    assert_eq!(
        resolve_redirect(&base, "/login"),
        "https://github.com/login"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verify_downloaded_asset_requires_sha256sums_and_matching_entry_on_all_platforms() {
    let dir = env::temp_dir().join(format!("zniff-verify-sums-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let payload = b"macos-dmg-installer-bytes";
    let dmg = dir.join("v0.2.0-zniff-macos-universal.dmg");

    // 1. Missing SHA256SUMS -> rejected and downloaded asset removed (including on macOS)
    fs::write(&dmg, payload).unwrap();
    let err_none = verify_downloaded_asset(&dmg, "zniff-macos-universal.dmg", None).unwrap_err();
    assert!(
        err_none.contains("no SHA256SUMS"),
        "unexpected error: {err_none}"
    );
    assert!(
        !dmg.exists(),
        "unverified download must be deleted when SHA256SUMS is missing"
    );

    // 2. SHA256SUMS present, but missing an entry for the downloaded macOS asset -> rejected & removed
    fs::write(&dmg, payload).unwrap();
    let other_hash = file_sha256(&dmg).unwrap();
    let sums_missing_asset = format!("{other_hash}  zniff-linux-x86_64.tar.gz\n");
    let err_missing_entry =
        verify_downloaded_asset(&dmg, "zniff-macos-universal.dmg", Some(&sums_missing_asset))
            .unwrap_err();
    assert!(
        err_missing_entry.contains("zniff-macos-universal.dmg"),
        "unexpected error: {err_missing_entry}"
    );
    assert!(
        !dmg.exists(),
        "unverified download must be deleted when asset entry is absent"
    );

    // 3. SHA256SUMS present with wrong SHA-256 -> rejected & removed
    fs::write(&dmg, payload).unwrap();
    let wrong_sums = format!("{}  zniff-macos-universal.dmg\n", "0".repeat(64));
    let err_mismatch =
        verify_downloaded_asset(&dmg, "zniff-macos-universal.dmg", Some(&wrong_sums)).unwrap_err();
    assert!(
        err_mismatch.contains("checksum mismatch"),
        "unexpected error: {err_mismatch}"
    );
    assert!(
        !dmg.exists(),
        "tampered download must be deleted on checksum mismatch"
    );

    // 4. Matching SHA-256 (case-insensitive hex and `*`/`./` filename prefixes) -> accepted & kept
    fs::write(&dmg, payload).unwrap();
    let expected_upper = other_hash.to_ascii_uppercase();
    let valid_sums = format!(
        "{}  zniff-linux-x86_64.tar.gz\n{expected_upper} *zniff-macos-universal.dmg\n",
        "a".repeat(64)
    );
    verify_downloaded_asset(&dmg, "zniff-macos-universal.dmg", Some(&valid_sums))
        .expect("matching SHA256SUMS entry must pass");
    assert!(dmg.exists(), "verified download must remain on disk");

    let dot_slash_sums = format!("{other_hash}  ./zniff-macos-universal.dmg\n");
    verify_downloaded_asset(&dmg, "zniff-macos-universal.dmg", Some(&dot_slash_sums))
        .expect("./asset form must also pass");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parse_upstream_proxy_strips_ipv6_brackets_and_guards_self_loop() {
    assert_eq!(
        parse_upstream_proxy("http://127.0.0.1:7890", 8878),
        Some(("127.0.0.1".into(), 7890))
    );
    assert_eq!(
        parse_upstream_proxy("http://[::1]:7890/", 8878),
        Some(("::1".into(), 7890))
    );
    assert_eq!(
        parse_upstream_proxy("[2001:db8::1]:8080", 8877),
        Some(("2001:db8::1".into(), 8080))
    );
    // Self-loop guards for both prod (8877) and dev (8878) listen ports across IPv4/IPv6/localhost
    assert_eq!(parse_upstream_proxy("127.0.0.1:8878", 8878), None);
    assert_eq!(parse_upstream_proxy("http://localhost:8877", 8877), None);
    assert_eq!(parse_upstream_proxy("http://[::1]:8878", 8878), None);
    assert_eq!(parse_upstream_proxy("2001:db8::1:8080", 8877), None);
    assert_eq!(
        parse_upstream_proxy_with_auth("http://alice:p%40ss@127.0.0.1:7890", 8878),
        Some((
            "127.0.0.1".into(),
            7890,
            Some(format!(
                "Basic {}",
                crate::session::base64_encode(b"alice:p@ss")
            ))
        ))
    );
}

#[test]
fn sweep_previous_bundles_removes_other_pids_and_keeps_current_pid() {
    let dir = env::temp_dir().join(format!("zniff-sweep-prev-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let cur_pid = 4242u32;
    let current_bundle = dir.join(format!("zniff-previous-{cur_pid}-1700000001.app"));
    let stale_bundle = dir.join("zniff-previous-99999-1700000000.app");
    let unrelated_dir = dir.join("other-folder.app");

    fs::create_dir_all(current_bundle.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(stale_bundle.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(&unrelated_dir).unwrap();

    sweep_previous_bundles_in(&dir, cur_pid);

    assert!(
        !stale_bundle.exists(),
        "other-PID previous bundle must be removed"
    );
    assert!(
        current_bundle.exists(),
        "current-PID previous bundle must stay"
    );
    assert!(unrelated_dir.exists(), "unrelated .app directory must stay");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn record_outcome_persists_and_clears_multiline_notes() {
    let dir = env::temp_dir().join(format!("zniff-update-notes-{}", process::id()));
    let _ = fs::remove_dir_all(&dir);
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let notes = "## v0.3.0\n- Fix \"updater\" truncation\n- Add hover release notes";

    record_outcome_in(
        &dir,
        now,
        &UpdateCheck::Newer {
            version: "v0.3.0".into(),
            notes: notes.into(),
        },
    );
    assert_eq!(nudge_in(&dir, "0.2.0").as_deref(), Some("v0.3.0"));
    assert_eq!(nudge_notes_in(&dir, "0.2.0").as_deref(), Some(notes));

    ignore_in(&dir, "v0.3.0");
    assert_eq!(nudge_notes_in(&dir, "0.2.0"), None);

    unignore_in(&dir);
    assert_eq!(nudge_notes_in(&dir, "0.2.0").as_deref(), Some(notes));

    record_outcome_in(&dir, now, &UpdateCheck::UpToDate);
    assert_eq!(nudge_notes_in(&dir, "0.2.0"), None);

    // Legacy check file cached before `notes` existed must trigger a refresh
    // even within the 48h cadence so hover release notes populate automatically.
    write_check_in(
        &dir,
        &CheckFile {
            checked_unix: 1_700_000_000,
            latest: Some("v0.3.0".into()),
            ignored: None,
            notes: None,
            published_at: None,
        },
    );
    assert!(auto_check_due_in(&dir, now + Duration::from_secs(60)));
    record_outcome_in(
        &dir,
        now + Duration::from_secs(60),
        &UpdateCheck::Newer {
            version: "v0.3.0".into(),
            notes: String::new(),
        },
    );
    assert!(!auto_check_due_in(&dir, now + Duration::from_secs(120)));
    assert_eq!(nudge_notes_in(&dir, "0.2.0"), None);

    let _ = fs::remove_dir_all(&dir);
}
