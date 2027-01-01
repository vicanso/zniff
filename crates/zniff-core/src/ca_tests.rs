use super::ca_pem::*;
use super::ca_trust::*;
use super::*;

#[test]
fn generates_a_leaf_for_a_host() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = std::env::temp_dir().join(format!("snoop-ca-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ca = Ca::open(&dir).unwrap();
    let config = ca.server_config("example.com", b"http/1.1").unwrap();
    assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);

    // Verify custom certificate loading via explicit paths and via `<data_dir>/certs/`
    let custom_key = KeyPair::generate().unwrap();
    let mut custom_params = CertificateParams::default();
    custom_params.subject_alt_names = vec![san_for("pin.example.com").unwrap()];
    let custom_cert = custom_params.self_signed(&custom_key).unwrap();
    let cert_file = dir.join("pin.crt");
    let key_file = dir.join("pin.key");
    fs::write(&cert_file, custom_cert.pem()).unwrap();
    fs::write(&key_file, custom_key.serialize_pem()).unwrap();
    let custom_cfg = ca
        .server_config_with_custom(
            "pin.example.com",
            b"h2",
            Some((&cert_file, Some(&key_file))),
        )
        .unwrap();
    assert_eq!(custom_cfg.alpn_protocols, vec![b"h2".to_vec()]);

    let certs_dir = dir.join("certs");
    fs::create_dir_all(&certs_dir).unwrap();
    let bundle_file = certs_dir.join("_wildcard.example.com.pem");
    fs::write(
        &bundle_file,
        format!("{}\n{}", custom_cert.pem(), custom_key.serialize_pem()),
    )
    .unwrap();
    assert!(ca.dir_custom_cert("sub.example.com").is_some());
    let dir_cfg = ca.server_config("sub.example.com", b"http/1.1").unwrap();
    assert_eq!(dir_cfg.alpn_protocols, vec![b"http/1.1".to_vec()]);

    let client_certs_dir = dir.join("client-certs");
    fs::create_dir_all(&client_certs_dir).unwrap();
    fs::write(
        client_certs_dir.join("mtls.example.com.pem"),
        format!("{}\n{}", custom_cert.pem(), custom_key.serialize_pem()),
    )
    .unwrap();
    assert!(ca.has_client_cert_in_dir("mtls.example.com"));
    assert!(
        ca.client_identity_for_host("mtls.example.com", None)
            .unwrap()
            .is_some()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn certutil_args_target_user_store_and_nss_db() {
    assert_eq!(
        windows_certutil_verify_args(CA_NAME),
        ["-user", "-verifystore", "Root", "zniff CA"]
    );
    assert_eq!(
        windows_certutil_del_args(LEGACY_CA_NAME),
        ["-user", "-delstore", "Root", "Snoop CA"]
    );
    let db = linux_nss_db("/home/alice");
    assert_eq!(db, "sql:/home/alice/.pki/nssdb");
    assert_eq!(
        linux_certutil_list_args(&db, CA_NAME),
        ["-d", "sql:/home/alice/.pki/nssdb", "-L", "-n", "zniff CA"]
    );
    assert_eq!(
        linux_certutil_del_args(&db, CA_NAME),
        ["-d", "sql:/home/alice/.pki/nssdb", "-D", "-n", "zniff CA"]
    );
    assert_eq!(
        macos_verify_cert_args("/tmp/zniff/ca.crt"),
        ["verify-cert", "-c", "/tmp/zniff/ca.crt", "-L"]
    );
    assert_eq!(
        macos_add_trusted_cert_args(
            "/Users/alice/Library/Keychains/login.keychain-db",
            "/tmp/zniff/ca.crt"
        ),
        [
            "add-trusted-cert",
            "-r",
            "trustRoot",
            "-k",
            "/Users/alice/Library/Keychains/login.keychain-db",
            "/tmp/zniff/ca.crt"
        ]
    );
}

#[test]
fn classify_trust_status_distinguishes_installed_untrusted() {
    assert_eq!(classify_trust_status(false, false), CaStatus::NotInstalled);
    assert_eq!(classify_trust_status(false, true), CaStatus::NotInstalled);
    assert_eq!(
        classify_trust_status(true, false),
        CaStatus::InstalledUntrusted
    );
    assert_eq!(classify_trust_status(true, true), CaStatus::Trusted);
    assert!(!CaStatus::NotInstalled.is_installed());
    assert!(CaStatus::InstalledUntrusted.is_installed());
    assert!(CaStatus::Trusted.is_installed());

    let ssl_only_dump = "\
Number of certs: 2
Cert 0: Other Root CA
   Number of trust settings : 0
Cert 1: zniff CA
   Number of trust settings : 1
   Trust Setting 0:
      Policy OID            : SSL
      Result Type           : kSecTrustSettingsResultTrustRoot
";
    assert!(parse_macos_trust_settings(ssl_only_dump, CA_NAME));
    assert!(!parse_macos_trust_settings(ssl_only_dump, "Other Root CA"));

    let deny_dump = "\
Cert 0: zniff CA
   Number of trust settings : 1
   Trust Setting 0:
      Result Type           : kSecTrustSettingsResultDeny
";
    assert!(!parse_macos_trust_settings(deny_dump, CA_NAME));
}

#[test]
fn parses_booted_simulators_and_builds_simctl_args() {
    let sample = "\
== Devices ==
-- iOS 17.5 --
    iPhone 15 (11111111-2222-3333-4444-555555555555) (Shutdown)
    iPhone 15 Pro (AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE) (Booted)
-- iOS 18.0 --
    iPad Pro 13-inch (M4) (12345678-9ABC-DEF0-1234-56789ABCDEF0) (Booted)
";
    let booted = parse_booted_simulators(sample);
    assert_eq!(
        booted,
        vec![
            (
                "iPhone 15 Pro".to_string(),
                "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE".to_string()
            ),
            (
                "iPad Pro 13-inch (M4)".to_string(),
                "12345678-9ABC-DEF0-1234-56789ABCDEF0".to_string()
            ),
        ]
    );
    assert_eq!(
        simctl_add_root_cert_args("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE", "/tmp/ca.crt"),
        [
            "simctl",
            "keychain",
            "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE",
            "add-root-cert",
            "/tmp/ca.crt"
        ]
    );
    let udid = "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE";
    let set = simctl_set_proxy_args(udid, 8877);
    assert_eq!(
        set,
        vec![
            vec![
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPEnable",
                "-int",
                "1"
            ],
            vec![
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPProxy",
                "-string",
                "127.0.0.1"
            ],
            vec![
                "simctl", "spawn", udid, "defaults", "write", "-g", "HTTPPort", "-int", "8877"
            ],
            vec![
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPSEnable",
                "-int",
                "1"
            ],
            vec![
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPSProxy",
                "-string",
                "127.0.0.1"
            ],
            vec![
                "simctl",
                "spawn",
                udid,
                "defaults",
                "write",
                "-g",
                "HTTPSPort",
                "-int",
                "8877"
            ],
        ]
        .into_iter()
        .map(|args| args.into_iter().map(str::to_string).collect::<Vec<_>>())
        .collect::<Vec<_>>()
    );
    assert_simctl_clear_proxy(udid);
}

fn assert_simctl_clear_proxy(udid: &str) {
    let clear = simctl_clear_proxy_args(udid);
    assert_eq!(clear.len(), 6);
    assert_eq!(
        clear[0],
        [
            "simctl",
            "spawn",
            udid,
            "defaults",
            "write",
            "-g",
            "HTTPEnable",
            "-int",
            "0"
        ]
        .map(str::to_string)
    );
    assert_eq!(
        clear[1],
        [
            "simctl",
            "spawn",
            udid,
            "defaults",
            "write",
            "-g",
            "HTTPSEnable",
            "-int",
            "0"
        ]
        .map(str::to_string)
    );
    assert!(clear[2..].iter().all(|args| args[4] == "delete"));
    assert_eq!(
        clear
            .iter()
            .map(|args| args[6].as_str())
            .collect::<Vec<_>>(),
        vec![
            "HTTPEnable",
            "HTTPSEnable",
            "HTTPProxy",
            "HTTPPort",
            "HTTPSProxy",
            "HTTPSPort",
        ]
    );
}

#[test]
fn detects_linux_distro_and_builds_system_ca_command() {
    assert_eq!(
        detect_linux_distro_from(Some("ID=ubuntu\nID_LIKE=debian\n"), false, false),
        LinuxDistroFamily::Debian
    );
    assert_eq!(
        detect_linux_distro_from(Some("ID=\"manjaro\"\nID_LIKE=arch\n"), false, false),
        LinuxDistroFamily::Arch
    );
    assert_eq!(
        detect_linux_distro_from(Some("ID=fedora\n"), false, false),
        LinuxDistroFamily::RedHat
    );
    assert_eq!(
        detect_linux_distro_from(Some("ID=\"opensuse-tumbleweed\"\n"), false, false),
        LinuxDistroFamily::Suse
    );
    assert_eq!(
        detect_linux_distro_from(None, true, false),
        LinuxDistroFamily::Arch
    );
    assert_eq!(
        linux_system_ca_command_for(
            LinuxDistroFamily::Debian,
            "/home/alice/.local/share/zniff/ca.crt"
        ),
        "sudo cp /home/alice/.local/share/zniff/ca.crt /usr/local/share/ca-certificates/zniff-ca.crt && sudo update-ca-certificates"
    );
    assert_eq!(
        linux_system_ca_command_for(
            LinuxDistroFamily::Arch,
            "/home/alice/My Config/zniff/ca.crt"
        ),
        "sudo trust anchor --store '/home/alice/My Config/zniff/ca.crt'"
    );
    assert_eq!(
        linux_system_ca_command_for(LinuxDistroFamily::RedHat, "/tmp/ca.crt"),
        "sudo cp /tmp/ca.crt /etc/pki/ca-trust/source/anchors/zniff-ca.crt && sudo update-ca-trust"
    );
}

#[test]
fn key_from_pem_detects_encrypted_pkcs8_key() {
    let pem = "-----BEGIN ENCRYPTED PRIVATE KEY-----\n\
               MIGbMF8GCSqGSIb3DQEFDTBKMCkGCSqGSIb3DQEFDDAcBAi+...\n\
               -----END ENCRYPTED PRIVATE KEY-----\n";
    let err = key_from_pem(pem).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("私钥已加密"), "expected encrypted hint: {msg}");
    assert!(
        msg.contains("ENCRYPTED PRIVATE KEY"),
        "expected PKCS#8 hint: {msg}"
    );
    assert!(
        msg.contains("openssl pkcs8 -in encrypted.key -out decrypted.key"),
        "expected openssl remediation command: {msg}"
    );
}

#[test]
fn key_from_pem_detects_legacy_openssl_encrypted_key() {
    let pem = "-----BEGIN RSA PRIVATE KEY-----\n\
               Proc-Type: 4,ENCRYPTED\n\
               DEK-Info: DES-EDE3-CBC,1234567812345678\n\
               \n\
               AAAA\n\
               -----END RSA PRIVATE KEY-----\n";
    let err = key_from_pem(pem).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("私钥已加密"), "expected encrypted hint: {msg}");
    assert!(
        msg.contains("Proc-Type: 4,ENCRYPTED"),
        "expected legacy hint: {msg}"
    );
    assert!(
        msg.contains("openssl rsa"),
        "expected openssl rsa hint: {msg}"
    );
}

#[test]
fn key_from_pem_reports_missing_key_block_when_only_cert_given() {
    let pem = "-----BEGIN CERTIFICATE-----\n\
               MIIB...fakecert...\n\
               -----END CERTIFICATE-----\n";
    let err = key_from_pem(pem).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("PEM 中未找到私钥块"),
        "expected missing key block message: {msg}"
    );
}

#[test]
fn host_normalization_utf8_cn_truncation_and_custom_cert_mtime_cache() {
    use std::io::Write;

    let dir = std::env::temp_dir().join(format!(
        "zniff-ca-norm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let ca = Ca::open(&dir).unwrap();

    // Trailing dot, uppercase, and bracketed IPv6 normalize to the same leaf cache entry.
    let _ = ca.server_config("Example.COM.", b"http/1.1").unwrap();
    let _ = ca.server_config("example.com", b"http/1.1").unwrap();
    assert_eq!(ca.leaves.read().unwrap().len(), 1);
    let _ = ca.server_config("[::1]", b"http/1.1").unwrap();
    assert_eq!(ca.leaves.read().unwrap().len(), 2);

    // > 64 byte multi-byte UTF-8 hostname must not panic at non-char boundary (index 64).
    // 22 * 3 bytes = 66 bytes ("测" is 3 bytes in UTF-8, so byte 64 is inside a character).
    let utf8_host = "测".repeat(22);
    assert_eq!(utf8_host.len(), 66);
    assert!(!utf8_host.is_char_boundary(64));
    // `san_for` rejects raw non-ASCII DNS names, while CommonName truncation runs before `san_for` without panicking.
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = ca.sign_leaf_config(&utf8_host);
    }));
    assert!(
        res.is_ok(),
        "sign_leaf_config must not panic on UTF-8 boundary"
    );

    // Custom cert cache hits on unchanged mtime and reloads when cert/key file changes.
    let k1 = KeyPair::generate().unwrap();
    let c1 = CertificateParams::new(vec!["custom.example.com".to_string()])
        .unwrap()
        .self_signed(&k1)
        .unwrap();
    let pem_path = dir.join("custom.pem");
    fs::write(&pem_path, format!("{}\n{}", c1.pem(), k1.serialize_pem())).unwrap();

    let id1 = ca
        .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
        .unwrap()
        .unwrap();
    let id1_cached = ca
        .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
        .unwrap()
        .unwrap();
    assert_eq!(id1.certs, id1_cached.certs);
    assert_eq!(id1.cert_path, pem_path);
    assert_eq!(ca.custom_certs.lock().unwrap().len(), 1);

    // Replace PEM on disk and bump mtime so cache invalidates cleanly.
    let k2 = KeyPair::generate().unwrap();
    let c2 = CertificateParams::new(vec!["custom.example.com".to_string()])
        .unwrap()
        .self_signed(&k2)
        .unwrap();
    // Force a distinct modification timestamp without sleeping long.
    let future_time = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
    let file = fs::File::create(&pem_path).unwrap();
    {
        let mut writer = std::io::BufWriter::new(&file);
        write!(writer, "{}\n{}", c2.pem(), k2.serialize_pem()).unwrap();
    }
    file.set_times(fs::FileTimes::new().set_modified(future_time))
        .unwrap();

    let id2 = ca
        .client_identity_for_host("custom.example.com", Some((&pem_path, None)))
        .unwrap()
        .unwrap();
    assert_ne!(
        id1.certs, id2.certs,
        "updated mtime must reload custom cert"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn custom_data_dir_prefers_cli_override_then_env() {
    assert_eq!(
        resolve_custom_data_dir(Some(Path::new("/cli/data")), Some("/env/data")),
        Some(PathBuf::from("/cli/data"))
    );
    assert_eq!(
        resolve_custom_data_dir(None, Some("  /data/zniff  ")),
        Some(PathBuf::from("/data/zniff"))
    );
    assert_eq!(resolve_custom_data_dir(None, Some("   ")), None);
    assert_eq!(resolve_custom_data_dir(Some(Path::new("")), None), None);
}

#[test]
fn data_dir_in_tests_is_isolated_from_platform_default() {
    let platform_dir = default_platform_data_dir();
    assert_eq!(
        platform_dir.file_name().and_then(|s| s.to_str()),
        Some("zniff")
    );
    let test_dir = default_data_dir();
    assert_ne!(test_dir, platform_dir);
    assert!(test_dir.starts_with(std::env::temp_dir()));
    if std::env::var_os("ZNIFF_DATA_DIR").is_none() {
        let resolved = data_dir();
        assert_eq!(resolved, test_dir);
        assert_ne!(resolved, platform_dir);
    }
}

#[test]
fn format_ca_common_name_includes_short_host_and_falls_back() {
    assert_eq!(format_ca_common_name(None), "zniff CA");
    assert_eq!(format_ca_common_name(Some("   ")), "zniff CA");
    assert_eq!(format_ca_common_name(Some("omarchy")), "zniff CA (omarchy)");
    assert_eq!(
        format_ca_common_name(Some("MacBook-Pro.local.")),
        "zniff CA (MacBook-Pro)"
    );
    assert_eq!(
        format_ca_common_name(Some("host(1).lan")),
        "zniff CA (host1)"
    );
    let long = "a".repeat(50);
    let formatted = format_ca_common_name(Some(&long));
    assert_eq!(formatted, format!("zniff CA ({})", "a".repeat(32)));
    assert!(formatted.len() <= 64);
}

#[test]
fn generated_ca_preserves_its_subject_cn_on_reload() {
    let dir = std::env::temp_dir().join(format!("zniff-ca-cn-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let ca = Ca::open(&dir).unwrap();
    let expected_cn = default_ca_common_name();
    assert_eq!(ca.ca_name(), expected_cn);

    let reloaded = Ca::open(&dir).unwrap();
    assert_eq!(reloaded.ca_name(), expected_cn);

    // Legacy/explicit "zniff CA" PEM on disk also keeps its CN on load.
    let legacy_key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, "zniff CA");
    params.distinguished_name = name;
    let legacy_cert = params.self_signed(&legacy_key).unwrap();
    let legacy_ca =
        Ca::from_pem(dir.clone(), legacy_cert.pem(), legacy_key.serialize_pem()).unwrap();
    assert_eq!(legacy_ca.ca_name(), "zniff CA");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn leaf_config_arc_reuses_arc_per_alpn_and_caps_lru_size() {
    let dir = std::env::temp_dir().join(format!("zniff-ca-lru-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ca = Ca::open(&dir).unwrap();

    let a1 = ca
        .server_config_with_custom("lru.example.com", b"h2", None)
        .unwrap();
    let a2 = ca
        .server_config_with_custom("LRU.EXAMPLE.COM.", b"h2", None)
        .unwrap();
    assert!(
        Arc::ptr_eq(&a1, &a2),
        "cache hit must reuse Arc<ServerConfig>"
    );

    let h1 = ca
        .server_config_with_custom("lru.example.com", b"http/1.1", None)
        .unwrap();
    assert_eq!(h1.alpn_protocols, vec![b"http/1.1".to_vec()]);
    assert_eq!(a1.alpn_protocols, vec![b"h2".to_vec()]);

    for idx in 0..(MAX_CACHED_LEAVES + 16) {
        let host = format!("h{idx}.lru.test");
        let _ = ca
            .server_config_with_custom(&host, b"http/1.1", None)
            .unwrap();
    }
    assert_eq!(ca.leaves.read().unwrap().len(), MAX_CACHED_LEAVES);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn spki_hashes_cover_root_and_minted_leaf_certificates() {
    let dir = std::env::temp_dir().join(format!("zniff-ca-spki-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let ca = Ca::open(&dir).unwrap();
    let hashes = ca.spki_hashes_base64();
    assert_eq!(hashes.len(), 2, "root CA and leaf key have distinct SPKI");
    for hash in &hashes {
        assert_eq!(hash.len(), 44, "Base64 SHA-256 must be 44 chars: {hash}");
    }

    let leaf_entry = ca.sign_leaf_entry("api.vicanso.dev", 1).unwrap();
    // Minted leaf shares `leaf_key`, so its DER SPKI hash must match `hashes[1]`.
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::NoCa;
    params.subject_alt_names = vec![san_for("api.vicanso.dev").unwrap()];
    let signed = params
        .signed_by(&ca.leaf_key, &ca.active.read().unwrap().issuer)
        .unwrap();
    let leaf_spki = extract_spki_der(signed.der().as_ref()).expect("leaf SPKI");
    let leaf_digest = ring::digest::digest(&ring::digest::SHA256, leaf_spki);
    let expected = crate::session::base64_encode(leaf_digest.as_ref());
    assert_eq!(hashes[1], expected);
    assert_eq!(leaf_entry.used_seq.load(Ordering::Relaxed), 1);

    let _ = fs::remove_dir_all(&dir);
}
