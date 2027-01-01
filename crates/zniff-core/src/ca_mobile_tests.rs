use super::*;
use crate::ca::{
    PlatformKind, clear_mobile_data_dir_for_test, data_dir, default_platform_data_dir_for,
    mobile_install_guidance, mobile_remove_guidance, should_probe_hostname,
};
use rcgen::{BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa};
use std::path::PathBuf;
use std::process::Command;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zniff-ca-mobile-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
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

struct MobileDirGuard;

impl Drop for MobileDirGuard {
    fn drop(&mut self) {
        clear_mobile_data_dir_for_test();
    }
}

fn make_signed_test_p12(
    is_ca: bool,
    cn: &str,
    mismatch_key: bool,
    password: &str,
) -> (Vec<u8>, Vec<u8>) {
    let cert_key = KeyPair::generate().expect("cert keygen");
    let mut params = CertificateParams::default();
    params.is_ca = if is_ca {
        IsCa::Ca(BasicConstraints::Unconstrained)
    } else {
        IsCa::NoCa
    };
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, cn);
    params.distinguished_name = name;
    let cert = params.self_signed(&cert_key).expect("self-sign cert");
    let cert_der = cert.der().to_vec();

    let bag_key = if mismatch_key {
        KeyPair::generate().expect("other keygen")
    } else {
        cert_key
    };
    let rng = SystemRandom::new();
    let attrs = encode_bag_attributes(cn, &cert_sha256_bytes(&cert_der)[..20], false);
    let cert_ci = encode_encrypted_data_ci(
        &rng,
        password,
        &der_tlv(0x30, &encode_cert_bag(&cert_der, &attrs)),
    )
    .expect("cert safe");
    let (key_alg, key_ct) =
        encrypt_pbes2_parts(&rng, password, &bag_key.serialize_der()).expect("encrypt key");
    let enc_key = der_seq(&[&key_alg, &der_tlv(0x04, &key_ct)]);
    let key_ci = encode_pkcs7_data_ci(&der_tlv(0x30, &encode_shrouded_key_bag(&enc_key, &attrs)));
    let mut auth_safe_seq = Vec::new();
    auth_safe_seq.extend_from_slice(&cert_ci);
    auth_safe_seq.extend_from_slice(&key_ci);
    let auth_safe_bytes = der_tlv(0x30, &auth_safe_seq);
    let auth_safe_ci = encode_pkcs7_data_ci(&auth_safe_bytes);
    let mac = encode_mac_data(&rng, password, &auth_safe_bytes).expect("mac");
    let mut pfx = der_integer_u64(3);
    pfx.extend_from_slice(&auth_safe_ci);
    pfx.extend_from_slice(&mac);
    (der_tlv(0x30, &pfx), cert_der)
}

fn decode_base64_ws(input: &str) -> Vec<u8> {
    let compact: String = input.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    crate::session::base64_decode(&compact).expect("valid base64")
}

#[test]
fn p12_export_validates_password_policy() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = TempDirGuard::new("pw-policy");
    let ca = Ca::open_in_dir(dir.path()).expect("open ca");

    for bad in ["", "   ", "\t\n", "12345", "abc\0def123"] {
        assert!(
            export_p12(&ca, bad).is_err(),
            "weak/invalid password {bad:?} must be rejected"
        );
    }
    assert!(export_p12(&ca, "p@ss🔑12").is_ok());
}

#[test]
fn p12_roundtrip_preserves_ca_fingerprint_spki_and_signs_leaves() {
    crate::tls_provider::install_default_crypto_provider();
    let src_dir = TempDirGuard::new("roundtrip-src");
    let dst_dir = TempDirGuard::new("roundtrip-dst");
    let src_ca = Ca::open_in_dir(src_dir.path()).expect("open src ca");
    let password = "zniff-🔑-Secret42";

    let p12 = export_p12(&src_ca, password).expect("export p12");
    let preview = preview_p12(&p12, password).expect("preview p12");
    assert!(preview.is_ca);
    assert_eq!(preview.ca_name, src_ca.ca_name());
    assert_eq!(preview.cert_der, src_ca.cert_der().as_ref());
    assert_eq!(
        preview.sha256_bytes,
        cert_sha256_bytes(src_ca.cert_der().as_ref())
    );
    assert_eq!(preview.spki_sha256_base64, src_ca.spki_hashes_base64()[0]);
    assert!(!dst_dir.path().join("ca.crt").exists());
    assert!(!dst_dir.path().join("ca.key").exists());

    let imported = import_p12(dst_dir.path(), &p12, password).expect("import p12");
    assert_eq!(imported.cert_der(), src_ca.cert_der());
    assert_eq!(imported.ca_name(), src_ca.ca_name());
    assert_eq!(
        imported.spki_hashes_base64()[0],
        src_ca.spki_hashes_base64()[0]
    );
    assert!(dst_dir.path().join("ca.crt").is_file());
    assert!(dst_dir.path().join("ca.key").is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dst_dir.path().join("ca.key"))
            .expect("ca.key metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "ca.key must have 0600 permissions");
    }

    let reloaded = Ca::open_in_dir(dst_dir.path()).expect("reload imported ca");
    assert_eq!(reloaded.cert_der(), src_ca.cert_der());
    let leaf = reloaded
        .server_config_with_custom("api.vicanso.dev", b"h2", None)
        .expect("sign leaf after import");
    assert_eq!(leaf.alpn_protocols, vec![b"h2".to_vec()]);
}

#[test]
fn p12_import_rejects_wrong_password_tamper_and_preserves_existing_files() {
    crate::tls_provider::install_default_crypto_provider();
    let src_dir = TempDirGuard::new("wrong-pw-src");
    let dst_dir = TempDirGuard::new("wrong-pw-dst");
    let src_ca = Ca::open_in_dir(src_dir.path()).expect("open src ca");
    let existing_ca = Ca::open_in_dir(dst_dir.path()).expect("open existing dst ca");
    let orig_crt = fs::read(dst_dir.path().join("ca.crt")).expect("orig crt");
    let orig_key = fs::read(dst_dir.path().join("ca.key")).expect("orig key");

    let p12 = export_p12(&src_ca, "correct-pass").expect("export p12");
    assert!(preview_p12(&p12, "").is_err());
    assert!(preview_p12(&p12, "wrong-pass").is_err());
    assert!(import_p12(dst_dir.path(), &p12, "wrong-pass").is_err());

    // Tamper MAC digest / envelope byte
    let mut tampered = p12.clone();
    let last_idx = tampered.len() - 10;
    tampered[last_idx] ^= 0xff;
    assert!(import_p12(dst_dir.path(), &tampered, "correct-pass").is_err());

    // Strip MacData from PFX (downgrade attack check)
    let (_, pfx_body, _) = read_der_tlv(&p12).expect("pfx");
    let (_, ver_body, rest) = read_der_tlv(pfx_body).expect("ver");
    let (_, safe_body, _) = read_der_tlv(rest).expect("authSafe");
    let mut stripped_pfx = der_tlv(0x02, ver_body);
    stripped_pfx.extend_from_slice(&der_tlv(0x30, safe_body));
    let no_mac_p12 = der_tlv(0x30, &stripped_pfx);
    assert!(import_p12(dst_dir.path(), &no_mac_p12, "correct-pass").is_err());

    // Existing CA files must remain byte-for-byte untouched after every failed import.
    assert_eq!(fs::read(dst_dir.path().join("ca.crt")).unwrap(), orig_crt);
    assert_eq!(fs::read(dst_dir.path().join("ca.key")).unwrap(), orig_key);
    assert_eq!(
        Ca::open_in_dir(dst_dir.path()).unwrap().cert_der(),
        existing_ca.cert_der()
    );
}

#[test]
fn p12_import_rejects_non_ca_leaf_mismatched_key_unencrypted_key_and_expired_cert() {
    crate::tls_provider::install_default_crypto_provider();
    let dst_dir = TempDirGuard::new("validate-constraints");
    let pw = "valid-pass-123";

    let (leaf_p12, _) = make_signed_test_p12(false, "leaf.vicanso.dev", false, pw);
    let err_leaf = preview_p12(&leaf_p12, pw).unwrap_err().to_string();
    assert!(
        err_leaf.contains("BasicConstraints") || err_leaf.contains("CA"),
        "expected CA constraint error: {err_leaf}"
    );
    assert!(import_p12(dst_dir.path(), &leaf_p12, pw).is_err());

    let (mismatch_p12, _) = make_signed_test_p12(true, "mismatch CA", true, pw);
    let err_mismatch = preview_p12(&mismatch_p12, pw).unwrap_err().to_string();
    assert!(
        err_mismatch.contains("不匹配"),
        "expected key/cert mismatch error: {err_mismatch}"
    );

    let (valid_p12, cert_der) = make_signed_test_p12(true, "valid CA", false, pw);
    let (not_before, not_after, is_ca) =
        parse_x509_ca_validity_and_is_ca(&cert_der).expect("validity");
    assert!(is_ca);
    assert!(import_p12_at(dst_dir.path(), &valid_p12, pw, not_before - 1).is_err());
    assert!(import_p12_at(dst_dir.path(), &valid_p12, pw, not_after + 1).is_err());

    // Unencrypted keyBag inside pkcs7-data even with valid MacData must be rejected.
    let key = KeyPair::generate().expect("keygen");
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let cert = params.self_signed(&key).expect("cert");
    let attrs = encode_bag_attributes(
        "plain",
        &cert_sha256_bytes(cert.der().as_ref())[..20],
        false,
    );
    let cert_bag = encode_cert_bag(cert.der().as_ref(), &attrs);
    let mut key_bag_body = der_tlv(0x06, OID_KEY_BAG);
    key_bag_body.extend_from_slice(&der_tlv(0xa0, &key.serialize_der()));
    key_bag_body.extend_from_slice(&attrs);
    let key_bag = der_tlv(0x30, &key_bag_body);
    let mut safe_seq = Vec::new();
    safe_seq.extend_from_slice(&cert_bag);
    safe_seq.extend_from_slice(&key_bag);
    let auth_safe_bytes = der_tlv(0x30, &encode_pkcs7_data_ci(&der_tlv(0x30, &safe_seq)));
    let auth_safe_ci = encode_pkcs7_data_ci(&auth_safe_bytes);
    let rng = SystemRandom::new();
    let mac = encode_mac_data(&rng, pw, &auth_safe_bytes).expect("mac");
    let mut pfx = der_integer_u64(3);
    pfx.extend_from_slice(&auth_safe_ci);
    pfx.extend_from_slice(&mac);
    let plain_key_p12 = der_tlv(0x30, &pfx);
    assert!(preview_p12(&plain_key_p12, pw).is_err());
}

fn find_openssl_bins() -> Vec<PathBuf> {
    let mut bins = Vec::new();
    for candidate in ["/opt/homebrew/bin/openssl", "/usr/bin/openssl", "openssl"] {
        let ok = Command::new(candidate)
            .arg("version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            let p = PathBuf::from(candidate);
            if !bins.contains(&p) {
                bins.push(p);
            }
        }
    }
    bins
}

#[test]
fn p12_openssl_cli_interop_if_available() {
    crate::tls_provider::install_default_crypto_provider();
    let bins = find_openssl_bins();
    if bins.is_empty() {
        return;
    }
    let dir = TempDirGuard::new("openssl-interop");
    let ca = Ca::open_in_dir(dir.path()).expect("open ca");
    let pw = "zniff-OpenSSL-Pass99";
    let exported_p12 = export_p12(&ca, pw).expect("export p12");
    let exported_path = dir.path().join("exported.p12");
    fs::write(&exported_path, &exported_p12).expect("write exported p12");

    for bin in &bins {
        let ver = Command::new(bin)
            .arg("version")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let info = Command::new(bin)
            .args([
                "pkcs12",
                "-info",
                "-in",
                exported_path.to_str().unwrap(),
                "-passin",
                &format!("pass:{pw}"),
                "-nodes",
            ])
            .output()
            .expect("run openssl pkcs12 -info");
        let stdout = String::from_utf8_lossy(&info.stdout);
        let stderr = String::from_utf8_lossy(&info.stderr);
        assert!(
            info.status.success(),
            "{bin:?} failed to parse exported .p12: {stderr}"
        );
        assert!(
            stderr.contains("MAC verified OK") || stderr.contains("MAC: sha256"),
            "{bin:?} unexpected MAC summary: {stderr}"
        );
        assert!(
            stdout.contains("-----BEGIN CERTIFICATE-----")
                && stdout.contains("-----BEGIN PRIVATE KEY-----"),
            "{bin:?} did not extract cert and key: {stdout}"
        );

        // OpenSSL 3+/4+ (unlike LibreSSL 3.3.x) supports UTF-8 non-BMP passwords in PKCS#12.
        // Pass via file to avoid Windows ANSI argv codepage mangling of non-ASCII passwords.
        if ver.starts_with("OpenSSL") {
            let unicode_pw = "zniff-密码-🔑99";
            let uni_pw_path = dir.path().join("unicode.pass");
            fs::write(&uni_pw_path, unicode_pw.as_bytes()).expect("write unicode pass");
            let uni_p12 = export_p12(&ca, unicode_pw).expect("export unicode p12");
            let uni_path = dir.path().join("unicode.p12");
            fs::write(&uni_path, &uni_p12).expect("write unicode p12");
            let uni_info = Command::new(bin)
                .args([
                    "pkcs12",
                    "-info",
                    "-in",
                    uni_path.to_str().unwrap(),
                    "-passin",
                    &format!("file:{}", uni_pw_path.to_str().unwrap()),
                    "-noout",
                ])
                .output()
                .expect("run openssl unicode pkcs12 -info");
            assert!(
                uni_info.status.success(),
                "{bin:?} failed unicode .p12: {}",
                String::from_utf8_lossy(&uni_info.stderr)
            );
        }
    }

    // Generate EC P-256 and RSA-2048 CA bundles via each available OpenSSL binary and import them.
    for (idx, bin) in bins.iter().enumerate() {
        for alg in ["ec", "rsa"] {
            let sub = dir.path().join(format!("import-{idx}-{alg}"));
            fs::create_dir_all(&sub).expect("mkdir sub");
            let key_pem = sub.join("ca.key");
            let crt_pem = sub.join("ca.crt");
            let p12_path = sub.join("openssl.p12");
            let openssl_cnf = sub.join("openssl.cnf");
            fs::write(
                &openssl_cnf,
                "[req]\nprompt = no\ndistinguished_name = dn\n[dn]\nCN = OpenSSL Interop CA\n",
            )
            .expect("write minimal openssl.cnf");
            let mut req = Command::new(bin);
            req.args(["req", "-x509", "-config"])
                .arg(&openssl_cnf)
                .arg("-newkey");
            if alg == "ec" {
                req.args(["ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"]);
            } else {
                req.args(["rsa:2048"]);
            }
            req.args([
                "-keyout",
                key_pem.to_str().unwrap(),
                "-out",
                crt_pem.to_str().unwrap(),
                "-days",
                "10",
                "-nodes",
                "-subj",
                "/CN=OpenSSL Interop CA",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
            ]);
            let req_out = req.output().expect("openssl req");
            assert!(
                req_out.status.success(),
                "{bin:?} req {alg} failed: {}",
                String::from_utf8_lossy(&req_out.stderr)
            );

            let exp_pw = "oPenSSL-Pass-42!";
            let exp_out = Command::new(bin)
                .args([
                    "pkcs12",
                    "-export",
                    "-in",
                    crt_pem.to_str().unwrap(),
                    "-inkey",
                    key_pem.to_str().unwrap(),
                    "-out",
                    p12_path.to_str().unwrap(),
                    "-name",
                    "OpenSSL Interop CA",
                    "-passout",
                    &format!("pass:{exp_pw}"),
                ])
                .output()
                .expect("openssl pkcs12 -export");
            assert!(
                exp_out.status.success(),
                "{bin:?} pkcs12 -export {alg} failed: {}",
                String::from_utf8_lossy(&exp_out.stderr)
            );

            let p12_bytes = fs::read(&p12_path).expect("read openssl p12");
            let expected_der = crate::ca::certs_from_pem(&fs::read_to_string(&crt_pem).unwrap())
                .unwrap()[0]
                .as_ref()
                .to_vec();
            let preview = preview_p12(&p12_bytes, exp_pw)
                .unwrap_or_else(|e| panic!("{bin:?} {alg} preview_p12 failed: {e:#}"));
            assert_eq!(preview.cert_der, expected_der);
            assert_eq!(
                preview.sha256_fingerprint,
                cert_sha256_fingerprint(&expected_der)
            );

            let dst = sub.join("zniff-ca");
            let imported = import_p12(&dst, &p12_bytes, exp_pw)
                .unwrap_or_else(|e| panic!("{bin:?} {alg} import_p12 failed: {e:#}"));
            assert_eq!(imported.cert_der().as_ref(), expected_der.as_slice());
            let leaf_cfg = imported
                .server_config_with_custom("test.vicanso.dev", b"http/1.1", None)
                .expect("sign leaf from OpenSSL imported CA");
            assert_eq!(leaf_cfg.alpn_protocols, vec![b"http/1.1".to_vec()]);
        }
    }
}

#[test]
fn ios_mobileconfig_xml_der_roundtrip_bilingual_and_escaping() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = TempDirGuard::new("mobileconfig");
    let key = KeyPair::generate().expect("keygen");
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let mut name = DistinguishedName::new();
    let special_cn = r#"zniff & <Test> "CA" '1'"#;
    name.push(DnType::CommonName, special_cn);
    params.distinguished_name = name;
    let cert = params.self_signed(&key).expect("self signed");
    let ca = Ca::from_pem_pair(dir.path().to_path_buf(), cert.pem(), key.serialize_pem())
        .expect("from_pem_pair");

    let zh_xml = build_ios_mobileconfig(&ca, Lang::Zh).expect("zh mobileconfig");
    let en_xml = build_ios_mobileconfig(&ca, Lang::En).expect("en mobileconfig");
    let zh_xml_2 = build_ios_mobileconfig(&ca, Lang::Zh).expect("deterministic zh");
    assert_eq!(
        zh_xml, zh_xml_2,
        "mobileconfig output must be deterministic"
    );

    for xml in [&zh_xml, &en_xml] {
        assert!(xml.contains("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<string>com.apple.security.root</string>"));
        assert!(xml.contains("<string>Configuration</string>"));
        assert!(xml.contains("<key>PayloadRemovalDisallowed</key>\n\t<false/>"));
        assert!(xml.contains("zniff &amp; &lt;Test&gt; &quot;CA&quot; &apos;1&apos;"));
        assert!(!xml.contains(special_cn), "raw XML chars must be escaped");

        let data_start = xml.find("<data>").expect("<data>") + "<data>".len();
        let data_end = xml[data_start..].find("</data>").expect("</data>") + data_start;
        let decoded = decode_base64_ws(&xml[data_start..data_end]);
        assert_eq!(
            decoded,
            ca.cert_der().as_ref(),
            "PayloadContent <data> must round-trip exact CA DER bytes"
        );

        let uuids: Vec<&str> = xml
            .match_indices("<key>PayloadUUID</key>")
            .map(|(pos, _)| {
                let after = &xml[pos..];
                let s = after.find("<string>").unwrap() + "<string>".len();
                let e = after[s..].find("</string>").unwrap() + s;
                &after[s..e]
            })
            .collect();
        assert_eq!(uuids.len(), 2);
        assert_ne!(
            uuids[0], uuids[1],
            "outer and inner PayloadUUID must be distinct"
        );
        for uuid in uuids {
            assert_eq!(uuid.len(), 36);
            assert_eq!(&uuid[8..9], "-");
            assert_eq!(&uuid[13..14], "-");
            assert_eq!(&uuid[18..19], "-");
            assert_eq!(&uuid[23..24], "-");
        }
    }

    assert!(zh_xml.contains("证书信任设置"));
    assert!(en_xml.contains("Certificate Trust Settings"));

    // Verify changing CA cert changes deterministic UUIDs/identifiers.
    let dir2 = TempDirGuard::new("mobileconfig-other");
    let ca2 = Ca::open_in_dir(dir2.path()).expect("other ca");
    let other_xml = build_ios_mobileconfig(&ca2, Lang::En).expect("other mobileconfig");
    assert_ne!(en_xml, other_xml);

    // Optional macOS `plutil -lint` check when running on macOS.
    if Command::new("plutil")
        .arg("-help")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let plist_path = dir.path().join("zniff.mobileconfig");
        fs::write(&plist_path, &zh_xml).expect("write mobileconfig");
        let lint = Command::new("plutil")
            .args(["-lint", plist_path.to_str().unwrap()])
            .output()
            .expect("run plutil -lint");
        assert!(
            lint.status.success(),
            "plutil -lint failed: {}",
            String::from_utf8_lossy(&lint.stderr)
        );
    }
}

#[test]
fn mobile_platform_isolation_and_data_dir_override() {
    crate::tls_provider::install_default_crypto_provider();
    let sandbox = TempDirGuard::new("mobile-sandbox");
    let injected = sandbox.path().join("app-group-container");

    {
        let _guard = MobileDirGuard;
        Ca::set_mobile_data_dir(&injected);
        assert_eq!(data_dir(), injected);
        let ca = Ca::open_default().expect("open default inside mobile dir");
        assert_eq!(ca.dir(), injected.as_path());
        assert!(injected.join("ca.crt").is_file());
        assert!(injected.join("ca.key").is_file());
    }
    assert_ne!(data_dir(), injected);

    let ios_dir = default_platform_data_dir_for(
        PlatformKind::Ios,
        Some("/var/mobile/Containers/Data/Application/UUID"),
        Some("/should/ignore/xdg"),
        None,
    );
    assert_eq!(
        ios_dir,
        PathBuf::from(
            "/var/mobile/Containers/Data/Application/UUID/Library/Application Support/zniff"
        )
    );
    assert!(!ios_dir.to_string_lossy().contains("xdg"));

    let android_dir = default_platform_data_dir_for(
        PlatformKind::Android,
        Some("/data/user/0/dev.zniff.app/files"),
        Some("/should/ignore/xdg"),
        None,
    );
    assert_eq!(
        android_dir,
        PathBuf::from("/data/user/0/dev.zniff.app/files/zniff")
    );
    assert!(!android_dir.to_string_lossy().contains(".local/share"));

    let linux_xdg = default_platform_data_dir_for(
        PlatformKind::Linux,
        Some("/home/alice"),
        Some("/custom/xdg"),
        None,
    );
    assert_eq!(linux_xdg, PathBuf::from("/custom/xdg/zniff"));

    assert!(!should_probe_hostname(PlatformKind::Ios));
    assert!(!should_probe_hostname(PlatformKind::Android));
    assert!(should_probe_hostname(PlatformKind::Macos));
    assert!(should_probe_hostname(PlatformKind::Linux));
    assert!(should_probe_hostname(PlatformKind::Windows));

    assert!(
        mobile_install_guidance(PlatformKind::Ios)
            .unwrap()
            .contains(".mobileconfig")
    );
    assert!(
        mobile_install_guidance(PlatformKind::Android)
            .unwrap()
            .contains("KeyChain")
    );
    assert!(mobile_remove_guidance(PlatformKind::Ios).is_some());
    assert!(mobile_remove_guidance(PlatformKind::Android).is_some());
    assert!(mobile_install_guidance(PlatformKind::Linux).is_none());
    assert!(mobile_remove_guidance(PlatformKind::Macos).is_none());
}

#[test]
fn p12_validation_and_import_localize_errors_in_english() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = TempDirGuard::new("pw-en");
    let ca = Ca::open_in_dir(dir.path()).expect("open ca");

    let short_err = validate_p12_export_password_in("123", Lang::En)
        .unwrap_err()
        .to_string();
    assert!(
        short_err.contains("at least 6 characters"),
        "expected English length error, got: {short_err}"
    );
    let empty_err = validate_p12_export_password_in("   ", Lang::En)
        .unwrap_err()
        .to_string();
    assert!(
        empty_err.contains("empty or whitespace"),
        "expected English empty error, got: {empty_err}"
    );

    let p12 = export_p12_in(&ca, "secret-42", Lang::En).expect("export p12 in EN");
    let empty_imp_err = import_p12_in(dir.path(), &p12, "", Lang::En)
        .map(|_| ())
        .unwrap_err()
        .to_string();
    assert!(
        empty_imp_err.contains("non-empty .p12 import password"),
        "expected English empty import password error, got: {empty_imp_err}"
    );

    let wrong_pw_err = import_p12_in(dir.path(), &p12, "wrong-pass", Lang::En)
        .map(|_| ())
        .unwrap_err()
        .to_string();
    assert!(
        wrong_pw_err.contains("Invalid PKCS#12 password"),
        "expected English wrong password error, got: {wrong_pw_err}"
    );
}

#[test]
fn ca_truststore_p12_contains_only_ca_cert_and_passes_mac_and_openssl_check() {
    crate::tls_provider::install_default_crypto_provider();
    let dir = TempDirGuard::new("truststore-p12");
    let ca = Ca::open_in_dir(dir.path()).expect("open ca");
    let (_, ca_der, _) = ca.export_materials();

    let p12 = build_ca_truststore_p12(&ca, "changeit").expect("build truststore p12");
    let certs = verify_truststore_p12(&p12, "changeit").expect("verify truststore p12");
    assert_eq!(certs, vec![ca_der.as_ref().to_vec()]);
    assert!(verify_truststore_p12(&p12, "wrongpass").is_err());

    let p12_path = dir.path().join("zniff-jvm-truststore.p12");
    fs::write(&p12_path, &p12).expect("write truststore p12");
    for bin in find_openssl_bins() {
        let info = Command::new(&bin)
            .args([
                "pkcs12",
                "-info",
                "-nokeys",
                "-in",
                p12_path.to_str().unwrap(),
                "-passin",
                "pass:changeit",
            ])
            .output()
            .expect("run openssl pkcs12");
        let stdout = String::from_utf8_lossy(&info.stdout);
        let stderr = String::from_utf8_lossy(&info.stderr);
        assert!(info.status.success(), "{bin:?} failed: {stderr}");
        assert!(stdout.contains("-----BEGIN CERTIFICATE-----"), "{stdout}");
        assert!(!stdout.contains("-----BEGIN PRIVATE KEY-----"), "{stdout}");
    }
}
