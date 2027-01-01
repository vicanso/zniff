use super::*;

#[test]
fn chromium_args_include_proxy_spki_and_isolated_profile() {
    let dir = Path::new("/tmp/zniff-chrome-profile");
    let spki = vec![
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_string(),
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=".to_string(),
    ];
    let args = build_chromium_args(8877, &spki, dir, None);
    assert!(args.contains(&"--proxy-server=http://127.0.0.1:8877".to_string()));
    assert!(args.contains(
        &"--ignore-certificate-errors-spki-list=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=,BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=".to_string()
    ));
    assert!(args.contains(&"--user-data-dir=/tmp/zniff-chrome-profile".to_string()));
    assert!(args.contains(&"--no-first-run".to_string()));
    assert_eq!(
        args.last().map(String::as_str),
        Some("http://127.0.0.1:8877/zniff")
    );

    let custom = build_chromium_args(8877, &spki, dir, Some("https://api.vicanso.dev"));
    assert_eq!(
        custom.last().map(String::as_str),
        Some("https://api.vicanso.dev")
    );

    let fallback = build_chromium_args(8877, &spki, dir, Some("javascript:alert(1)"));
    assert_eq!(
        fallback.last().map(String::as_str),
        Some("http://127.0.0.1:8877/zniff")
    );
}

#[test]
fn macos_terminal_script_exports_proxy_auth_and_self_cleans() {
    let script =
        build_macos_terminal_script(18878, Path::new("/tmp/zniff data/ca.crt"), "alice:s3cr@t");
    assert!(script.contains("export https_proxy=http://alice:s3cr%40t@127.0.0.1:18878"));
    assert!(script.contains("export SSL_CERT_FILE='/tmp/zniff data/ca.crt'"));
    assert!(script.contains("[zniff] Proxy active -> http://127.0.0.1:18878"));
    assert!(script.contains("rm -f -- \"$0\""));
}

#[test]
fn adb_devices_parser_and_arg_builders_skip_offline_devices() {
    let sample = "\
* daemon not running; starting now at tcp:5037
List of devices attached
emulator-5554\tdevice product:sdk_gphone64_arm64
R5CR123456A\toffline
192.168.1.9:5555\tunauthorized
emulator-5556\tdevice
";
    assert_eq!(
        parse_adb_devices(sample),
        vec!["emulator-5554", "emulator-5556"]
    );
    assert_eq!(
        adb_reverse_args("emulator-5554", 8877),
        vec!["-s", "emulator-5554", "reverse", "tcp:8877", "tcp:8877"]
    );
    assert_eq!(
        adb_set_proxy_args("emulator-5554", 8877),
        vec![
            "-s",
            "emulator-5554",
            "shell",
            "settings",
            "put",
            "global",
            "http_proxy",
            "127.0.0.1:8877"
        ]
    );
    assert_eq!(
        adb_clear_proxy_args("emulator-5554"),
        vec![
            "-s",
            "emulator-5554",
            "shell",
            "settings",
            "put",
            "global",
            "http_proxy",
            ":0"
        ]
    );
    assert_eq!(
        adb_reverse_remove_args("emulator-5554", 8877),
        vec!["-s", "emulator-5554", "reverse", "--remove", "tcp:8877"]
    );
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = LAUNCH_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zniff-launcher-test-{}-{}-{seq}",
            tag,
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_test_file(path: &Path, content: &str, executable: bool) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write test file");
    #[cfg(unix)]
    {
        let mode = if executable { 0o755 } else { 0o644 };
        let mut perms = fs::metadata(path).expect("stat test file").permissions();
        perms.set_mode(mode);
        fs::set_permissions(path, perms).expect("chmod test file");
    }
    let _ = executable;
}

#[test]
fn adb_resolver_follows_layer_priority_and_symlinks() {
    let root = TempDirGuard::new("adb-priority");
    let override_file = root.path().join("override-file").join(ADB_BIN_NAME);
    let override_dir = root.path().join("override-dir");
    let override_dir_bin = override_dir.join(ADB_BIN_NAME);
    let path_non_exec_dir = root.path().join("path-non-exec");
    let path_non_exec_bin = path_non_exec_dir.join(ADB_BIN_NAME);
    let path_exec_dir = root.path().join("path-exec");
    let path_real_target = root.path().join("caskroom").join(ADB_BIN_NAME);
    let path_exec_bin = path_exec_dir.join(ADB_BIN_NAME);
    let android_home = root.path().join("android-home");
    let android_home_bin = android_home.join("platform-tools").join(ADB_BIN_NAME);
    let sdk_root = root.path().join("sdk-root");
    let sdk_root_bin = sdk_root.join("platform-tools").join(ADB_BIN_NAME);
    let extra_dir = root.path().join("extra-paths-bin");
    let extra_bin = extra_dir.join(ADB_BIN_NAME);
    let paths_file = root.path().join("paths");

    write_test_file(&override_file, "#!/bin/sh\n", true);
    write_test_file(&override_dir_bin, "#!/bin/sh\n", true);
    write_test_file(&path_real_target, "#!/bin/sh\n", true);
    #[cfg(unix)]
    {
        write_test_file(&path_non_exec_bin, "not executable", false);
        fs::create_dir_all(&path_exec_dir).expect("create symlink parent");
        std::os::unix::fs::symlink(&path_real_target, &path_exec_bin).expect("create adb symlink");
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(&path_non_exec_bin).expect("create blocking dir");
        write_test_file(&path_exec_bin, "exe", true);
    }
    write_test_file(&android_home_bin, "#!/bin/sh\n", true);
    write_test_file(&sdk_root_bin, "#!/bin/sh\n", true);
    write_test_file(&extra_bin, "#!/bin/sh\n", true);
    write_test_file(
        &paths_file,
        &format!("# comment\n\n  {}  \n# trailing\n", extra_dir.display()),
        false,
    );

    let joined_path =
        std::env::join_paths([&path_non_exec_dir, &path_exec_dir]).expect("join PATH");
    let mut env = AdbLookupEnv {
        override_bin: Some(override_file.clone()),
        path_var: Some(joined_path),
        android_home: Some(android_home),
        android_sdk_root: Some(sdk_root),
        home_dir: None,
        #[cfg(target_os = "windows")]
        local_app_data: None,
        extra_path_files: vec![paths_file.clone(), root.path().join("missing-paths")],
    };

    assert_eq!(resolve_adb_from_env(&env), Some(override_file));

    env.override_bin = Some(override_dir);
    assert_eq!(resolve_adb_from_env(&env), Some(override_dir_bin));

    env.override_bin = None;
    assert_eq!(resolve_adb_from_env(&env), Some(path_exec_bin));

    env.path_var = None;
    assert_eq!(resolve_adb_from_env(&env), Some(android_home_bin));

    env.android_home = None;
    assert_eq!(resolve_adb_from_env(&env), Some(sdk_root_bin));

    env.android_sdk_root = None;
    assert_eq!(
        read_path_dirs_from_files(&env.extra_path_files),
        vec![extra_dir]
    );
    assert!(well_known_adb_candidates(&env).contains(&extra_bin));
    let empty_env = AdbLookupEnv {
        override_bin: None,
        path_var: None,
        android_home: None,
        android_sdk_root: None,
        home_dir: None,
        #[cfg(target_os = "windows")]
        local_app_data: None,
        extra_path_files: Vec::new(),
    };
    if !well_known_adb_candidates(&empty_env)
        .into_iter()
        .any(|candidate| is_executable_file(&candidate))
    {
        assert_eq!(resolve_adb_from_env(&env), Some(extra_bin));
    }
}

#[cfg(unix)]
#[test]
fn adb_login_shell_output_parser_skips_noise_and_non_executables() {
    let root = TempDirGuard::new("adb-shell-parse");
    let valid_bin = root.path().join("bin").join("adb");
    let non_exec = root.path().join("plain").join("adb");
    let missing_bin = root.path().join("missing").join("adb");
    write_test_file(&valid_bin, "#!/bin/sh\n", true);
    write_test_file(&non_exec, "not executable", false);

    let noisy = format!(
        "Welcome banner\nalias adb='echo hi'\nadb\n{}\n{}\n{}\n",
        valid_bin.display(),
        missing_bin.display(),
        non_exec.display(),
    );
    assert_eq!(parse_login_shell_path(&noisy), Some(valid_bin));
    assert_eq!(
        parse_login_shell_path(&format!(
            "alias adb='foo'\n{}\n{}\n",
            missing_bin.display(),
            non_exec.display()
        )),
        None
    );
}

#[cfg(unix)]
#[test]
fn adb_login_shell_probe_enforces_timeout() {
    let root = TempDirGuard::new("adb-shell-timeout");
    let slow_shell = root.path().join("slow-sh");
    write_test_file(&slow_shell, "#!/bin/sh\nexec sleep 30\n", true);

    let start = Instant::now();
    let found = probe_adb_in_shell(&slow_shell, Duration::from_millis(120));
    assert_eq!(found, None);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "timed out probe took too long: {:?}",
        start.elapsed()
    );
}

#[test]
fn proxied_terminal_script_and_vars_inject_jvm_truststore_pip_and_node_proxy() {
    let root = TempDirGuard::new("term-truststore");
    let ca = Ca::open(root.path()).expect("open temp ca");
    let ts_path = crate::jvm_trust::ensure_jvm_truststore_with(&ca, None).expect("build p12");

    let script = build_macos_terminal_script_with_truststore(
        18878,
        &ca.cert_path(),
        Some(&ts_path),
        "alice:s3cr@t",
    );
    let ts_str = ts_path.to_string_lossy();
    let expected_java = format!(
        "export JAVA_TOOL_OPTIONS='-Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort=18878 -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort=18878 -Djavax.net.ssl.trustStore={ts_str} -Djavax.net.ssl.trustStorePassword=changeit -Djavax.net.ssl.trustStoreType=PKCS12'"
    );
    assert!(script.contains(&expected_java));
    assert!(script.contains("export GRADLE_OPTS='-Dhttp.proxyHost=127.0.0.1"));
    assert!(script.contains("export MAVEN_OPTS='-Dhttp.proxyHost=127.0.0.1"));
    assert!(script.contains("export PIP_CERT="));
    assert!(script.contains("export NODE_USE_ENV_PROXY=1"));
    assert!(script.contains("[zniff] JVM PKCS12   ->"));

    let vars = terminal_env_vars_for_launch(18878, &ca.cert_path(), Some(&ts_path), "alice:s3cr@t");
    assert_eq!(
        vars.iter()
            .find(|(k, _)| *k == "NODE_USE_ENV_PROXY")
            .map(|(_, v)| v.as_str()),
        Some("1")
    );
    assert_eq!(
        vars.iter()
            .find(|(k, _)| *k == "PIP_CERT")
            .map(|(_, v)| v.as_str()),
        Some(ca.cert_path().to_string_lossy().as_ref())
    );
    let java_val = vars
        .iter()
        .find(|(k, _)| *k == "JAVA_TOOL_OPTIONS")
        .map(|(_, v)| v.as_str())
        .unwrap();
    assert!(java_val.contains("-Djavax.net.ssl.trustStoreType=PKCS12"));
    assert!(java_val.contains("-Djavax.net.ssl.trustStorePassword=changeit"));
    assert!(java_val.contains(ts_str.as_ref()));
}

#[test]
fn launch_app_with_proxy_resolves_bundles_chromium_and_regular_binaries() {
    let root = TempDirGuard::new("launch-app-spec");
    let ca = Ca::open(root.path()).expect("open temp ca");
    let ts_path = crate::jvm_trust::ensure_jvm_truststore_with(&ca, None).expect("build p12");

    // 1. macOS `.app` bundle with Info.plist CFBundleExecutable pointing to Chromium-family binary
    let chrome_bundle = root.path().join("MyChrome.app");
    let chrome_bin = chrome_bundle.join("Contents/MacOS/Google Chrome");
    fs::create_dir_all(chrome_bin.parent().unwrap()).unwrap();
    fs::write(
        chrome_bundle.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>Google Chrome</string>
</dict></plist>"#,
    )
    .unwrap();
    write_test_file(&chrome_bin, "#!/bin/sh\nexit 0\n", true);

    let profile_dir = root.path().join("chrome-prof");
    let spec = build_app_launch_spec(
        &ca,
        19111,
        "alice:p@ss",
        &chrome_bundle,
        Some(&ts_path),
        Some(&profile_dir),
    )
    .expect("chrome bundle spec");
    assert_eq!(spec.display_name, "MyChrome");
    assert_eq!(spec.exec_path, chrome_bin);
    assert!(spec.is_chromium);
    assert!(
        spec.args
            .contains(&"--proxy-server=http://127.0.0.1:19111".to_string())
    );
    assert!(
        spec.args
            .iter()
            .any(|a| a.starts_with("--ignore-certificate-errors-spki-list="))
    );
    assert!(
        spec.env
            .iter()
            .any(|(k, v)| *k == "HTTPS_PROXY" && v == "http://alice:p%40ss@127.0.0.1:19111")
    );
    assert!(
        spec.env
            .iter()
            .any(|(k, v)| *k == "JAVA_TOOL_OPTIONS" && v.contains("zniff-jvm-truststore.p12"))
    );

    // 2. Non-Chromium standalone executable injects env without Chromium SPKI args
    let (tool_name, tool_body) = if cfg!(windows) {
        ("custom-cli.cmd", "@echo off\r\nexit /b 0\r\n")
    } else {
        ("custom-cli", "#!/bin/sh\nexit 0\n")
    };
    let tool_path = root.path().join(tool_name);
    write_test_file(&tool_path, tool_body, true);
    let cli_spec =
        build_app_launch_spec(&ca, 19111, "", &tool_path, Some(&ts_path), None).expect("cli spec");
    assert!(!cli_spec.is_chromium);
    assert!(cli_spec.args.is_empty());
    assert!(
        cli_spec
            .env
            .iter()
            .any(|(k, v)| *k == "PIP_CERT" && v == ca.cert_path().to_string_lossy().as_ref())
    );

    // 3. Real spawn of benign executable returns clean display name
    let launched = launch_app_with_proxy(&ca, 19111, "", &tool_path).expect("launch dummy script");
    assert_eq!(launched, "custom-cli");
}
