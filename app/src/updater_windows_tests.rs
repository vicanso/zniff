use std::ffi::OsStr;
use std::io::Write;

use flate2::Compression;
use flate2::Crc;
use flate2::write::DeflateEncoder;

use super::windows_install::*;
use super::*;

struct ZipSpec<'a> {
    name: &'a str,
    data: &'a [u8],
    method: u16,
    override_crc: Option<u32>,
}

fn build_synthetic_pe(machine: u16, characteristics: u16, opt_magic: u16) -> Vec<u8> {
    let mut buf = vec![0u8; 512];
    buf[0..2].copy_from_slice(b"MZ");
    let pe_off: usize = 0x80;
    buf[0x3C..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());
    buf[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
    buf[pe_off + 4..pe_off + 6].copy_from_slice(&machine.to_le_bytes());
    buf[pe_off + 20..pe_off + 22].copy_from_slice(&240u16.to_le_bytes());
    buf[pe_off + 22..pe_off + 24].copy_from_slice(&characteristics.to_le_bytes());
    buf[pe_off + 24..pe_off + 26].copy_from_slice(&opt_magic.to_le_bytes());
    buf
}

fn build_test_zip(entries: &[ZipSpec<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for spec in entries {
        let mut crc = Crc::new();
        crc.update(spec.data);
        let crc_val = spec.override_crc.unwrap_or_else(|| crc.sum());
        let compressed = match spec.method {
            0 => spec.data.to_vec(),
            8 => {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(spec.data).unwrap();
                enc.finish().unwrap()
            }
            other => panic!("unsupported test zip method {other}"),
        };
        let is_dir = spec.name.ends_with('/');
        let name_bytes = spec.name.as_bytes();
        let local_offset = out.len() as u32;

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&spec.method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc_val.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&compressed);

        // Central directory header
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&spec.method.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&crc_val.to_le_bytes());
        cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(spec.data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&(if is_dir { 0x10u32 } else { 0u32 }).to_le_bytes());
        cd.extend_from_slice(&local_offset.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    // End of central directory
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn windows_install_stages_validates_swaps_and_syncs_siblings() {
    let root = env::temp_dir().join(format!("zniff-win-ok-{}", process::id()));
    let _ = fs::remove_dir_all(&root);
    let install_dir = root.join("D_Programs_zniff");
    fs::create_dir_all(install_dir.join("nsh")).unwrap();

    let old_exe = b"old-zniff-exe-bytes";
    let target_exe = install_dir.join("zniff.exe");
    fs::write(&target_exe, old_exe).unwrap();
    fs::write(install_dir.join("nsh/app.json"), br#"{"version":"0.8.0"}"#).unwrap();
    fs::write(install_dir.join("unins000.exe"), b"inno-uninstaller").unwrap();
    fs::write(install_dir.join("WinDivert64.sys"), b"windivert-driver").unwrap();

    let new_exe = build_synthetic_pe(0x8664, 0x0022, 0x020B);
    let new_app_json = br#"{"version":"0.9.0"}"#;
    let new_icon = b"ICO-NEW-BYTES";
    let zip_bytes = build_test_zip(&[
        ZipSpec {
            name: "zniff/",
            data: b"",
            method: 0,
            override_crc: None,
        },
        ZipSpec {
            name: "zniff/zniff.exe",
            data: &new_exe,
            method: 8,
            override_crc: None,
        },
        ZipSpec {
            name: "zniff/nsh/",
            data: b"",
            method: 0,
            override_crc: None,
        },
        ZipSpec {
            name: "zniff/nsh/app.json",
            data: new_app_json,
            method: 8,
            override_crc: None,
        },
        ZipSpec {
            name: "zniff/nsh/icon.ico",
            data: new_icon,
            method: 0,
            override_crc: None,
        },
    ]);
    let zip_path = root.join("zniff-windows-x86_64.zip");
    fs::write(&zip_path, &zip_bytes).unwrap();

    install_windows_archive_over(&zip_path, &target_exe, "x86_64", 4242)
        .expect("valid x86_64 zip must install in place");

    assert_eq!(fs::read(&target_exe).unwrap(), new_exe);
    assert_eq!(
        fs::read(target_exe.with_extension("exe.old")).unwrap(),
        old_exe
    );
    assert_eq!(
        fs::read(install_dir.join("nsh/app.json")).unwrap(),
        new_app_json
    );
    assert_eq!(
        fs::read(install_dir.join("nsh/icon.ico")).unwrap(),
        new_icon
    );
    assert_eq!(
        fs::read(install_dir.join("unins000.exe")).unwrap(),
        b"inno-uninstaller"
    );
    assert_eq!(
        fs::read(install_dir.join("WinDivert64.sys")).unwrap(),
        b"windivert-driver"
    );
    assert!(
        !install_dir.join(format!("{STAGE_DIR_PREFIX}4242")).exists(),
        "staging directory must be removed after install"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn windows_install_rejects_empty_corrupt_dll_and_wrong_arch_before_moving_target() {
    let root = env::temp_dir().join(format!("zniff-win-bad-pe-{}", process::id()));
    let _ = fs::remove_dir_all(&root);
    let install_dir = root.join("install");
    fs::create_dir_all(&install_dir).unwrap();
    let target_exe = install_dir.join("zniff.exe");
    let standing = build_synthetic_pe(0x8664, 0x0022, 0x020B);
    fs::write(&target_exe, &standing).unwrap();

    let arm64_pe = build_synthetic_pe(0xAA64, 0x0022, 0x020B);
    let dll_pe = build_synthetic_pe(0x8664, 0x2002, 0x020B);
    let bad_payloads: [(&str, &[u8]); 4] = [
        ("empty", b""),
        ("non-pe", b"<html>502 Bad Gateway</html>"),
        ("dll", &dll_pe),
        ("arm64-on-x64", &arm64_pe),
    ];

    for (label, payload) in bad_payloads {
        let zip_bytes = build_test_zip(&[ZipSpec {
            name: "zniff/zniff.exe",
            data: payload,
            method: 8,
            override_crc: None,
        }]);
        let zip_path = root.join(format!("{label}.zip"));
        fs::write(&zip_path, &zip_bytes).unwrap();

        let err = install_windows_archive_over(&zip_path, &target_exe, "x86_64", 5150).unwrap_err();
        assert!(!err.is_empty(), "{label} must return an error");
        assert_eq!(
            fs::read(&target_exe).unwrap(),
            standing,
            "{label} must leave standing zniff.exe untouched"
        );
        assert!(
            !target_exe.with_extension("exe.old").exists(),
            "{label} must never create zniff.exe.old"
        );
        assert!(
            !install_dir.join(format!("{STAGE_DIR_PREFIX}5150")).exists(),
            "{label} must clean staging dir"
        );
    }

    // ARM64 PE validates successfully when host arch is aarch64.
    let valid_arm64_zip = build_test_zip(&[ZipSpec {
        name: "zniff/zniff.exe",
        data: &arm64_pe,
        method: 8,
        override_crc: None,
    }]);
    let arm_zip_path = root.join("arm64-ok.zip");
    fs::write(&arm_zip_path, &valid_arm64_zip).unwrap();
    let arm_target = root.join("arm64-install/zniff.exe");
    fs::create_dir_all(arm_target.parent().unwrap()).unwrap();
    fs::write(&arm_target, b"old-arm64").unwrap();
    install_windows_archive_over(&arm_zip_path, &arm_target, "aarch64", 6000)
        .expect("aarch64 binary must install on aarch64");
    assert_eq!(fs::read(&arm_target).unwrap(), arm64_pe);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn windows_install_rejects_bad_crc_and_zip_slip_before_moving_target() {
    let root = env::temp_dir().join(format!("zniff-win-zip-sec-{}", process::id()));
    let _ = fs::remove_dir_all(&root);
    let install_dir = root.join("install");
    fs::create_dir_all(&install_dir).unwrap();
    let target_exe = install_dir.join("zniff.exe");
    let standing = b"standing-good-exe";
    fs::write(&target_exe, standing).unwrap();

    let pe = build_synthetic_pe(0x8664, 0x0022, 0x020B);
    let bad_crc_zip = root.join("bad-crc.zip");
    fs::write(
        &bad_crc_zip,
        build_test_zip(&[ZipSpec {
            name: "zniff/zniff.exe",
            data: &pe,
            method: 8,
            override_crc: Some(0xDEAD_BEEF),
        }]),
    )
    .unwrap();
    let crc_err =
        install_windows_archive_over(&bad_crc_zip, &target_exe, "x86_64", 7100).unwrap_err();
    assert!(crc_err.contains("CRC-32"), "unexpected error: {crc_err}");
    assert_eq!(fs::read(&target_exe).unwrap(), standing);

    for bad_name in ["../escape.exe", r"C:\escape.exe", "/abs/escape.exe"] {
        let slip_zip = root.join("slip.zip");
        fs::write(
            &slip_zip,
            build_test_zip(&[ZipSpec {
                name: bad_name,
                data: &pe,
                method: 0,
                override_crc: None,
            }]),
        )
        .unwrap();
        let slip_err =
            install_windows_archive_over(&slip_zip, &target_exe, "x86_64", 7101).unwrap_err();
        assert!(!slip_err.is_empty());
        assert_eq!(fs::read(&target_exe).unwrap(), standing);
        assert!(!root.join("escape.exe").exists());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn windows_relaunch_command_invokes_exe_directly_with_wait_env() {
    let cases = if cfg!(windows) {
        [
            r"D:\Programs\zniff\zniff.exe",
            r"C:\Program Files (x86)\zniff\zniff.exe",
        ]
    } else {
        [
            "/D/Programs/zniff/zniff.exe",
            "/C/Program Files (x86)/zniff/zniff.exe",
        ]
    };
    for raw in cases {
        let exe = Path::new(raw);
        let cmd = build_windows_relaunch_command(exe, 12345);
        assert_eq!(cmd.get_program(), OsStr::new(raw));
        assert_eq!(cmd.get_args().count(), 0);
        assert_eq!(
            cmd.get_current_dir(),
            exe.parent(),
            "relaunch should preserve target install directory"
        );
        let wait_env = cmd
            .get_envs()
            .find(|(k, _)| *k == OsStr::new(NSH_RESTART_AFTER_ENV))
            .and_then(|(_, v)| v);
        assert_eq!(wait_env, Some(OsStr::new("12345")));
    }
}

#[test]
fn windows_sweep_removes_stale_update_artifacts_and_preserves_current_pid() {
    let root = env::temp_dir().join(format!("zniff-win-sweep-{}", process::id()));
    let _ = fs::remove_dir_all(&root);
    let install_dir = root.join("install");
    let temp_dir = root.join("temp");
    fs::create_dir_all(install_dir.join("nsh")).unwrap();
    fs::create_dir_all(&temp_dir).unwrap();

    let exe = install_dir.join("zniff.exe");
    fs::write(&exe, b"live").unwrap();
    let exe_old = exe.with_extension("exe.old");
    fs::write(&exe_old, b"old").unwrap();

    let stale_stage = install_dir.join(format!("{STAGE_DIR_PREFIX}9999"));
    let current_stage = install_dir.join(format!("{STAGE_DIR_PREFIX}4242"));
    fs::create_dir_all(&stale_stage).unwrap();
    fs::create_dir_all(&current_stage).unwrap();

    let stale_old_root = install_dir.join(format!("{OLD_ENTRY_PREFIX}9999-zniff.exe"));
    let stale_old_nsh = install_dir
        .join("nsh")
        .join(format!("{OLD_ENTRY_PREFIX}9999-icon.ico"));
    let current_old = install_dir.join(format!("{OLD_ENTRY_PREFIX}4242-zniff.exe"));
    fs::write(&stale_old_root, b"stale").unwrap();
    fs::write(&stale_old_nsh, b"stale").unwrap();
    fs::write(&current_old, b"keep").unwrap();

    let keep_user = install_dir.join("config-backup.old");
    fs::write(&keep_user, b"user-data").unwrap();

    let legacy_temp = temp_dir.join(format!("{LEGACY_TEMP_UNPACK_PREFIX}8888"));
    fs::create_dir_all(&legacy_temp).unwrap();

    sweep_windows_leftovers_in(&exe, &temp_dir, 4242);

    assert!(!exe_old.exists());
    assert!(!stale_stage.exists());
    assert!(current_stage.exists());
    assert!(!stale_old_root.exists());
    assert!(!stale_old_nsh.exists());
    assert!(current_old.exists());
    assert!(keep_user.exists());
    assert!(!legacy_temp.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn windows_system32_tar_path_avoids_bare_path_lookup() {
    assert_eq!(
        system32_tar_path_from(Some(OsStr::new(r"C:\Windows"))),
        PathBuf::from(r"C:\Windows")
            .join("System32")
            .join("tar.exe")
    );
    assert_eq!(
        system32_tar_path_from(None),
        PathBuf::from(r"C:\Windows")
            .join("System32")
            .join("tar.exe")
    );
}
