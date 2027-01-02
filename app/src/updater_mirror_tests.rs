use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use super::check::*;
use super::*;

type RouteMap = HashMap<String, (u16, Vec<u8>)>;

struct MockHttpServer {
    base_url: String,
    paths: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockHttpServer {
    fn start(routes: RouteMap) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let paths = Arc::new(Mutex::new(Vec::new()));
        let paths_bg = Arc::clone(&paths);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut reader = BufReader::new(&stream);
                        let mut first = String::new();
                        if reader.read_line(&mut first).unwrap_or(0) == 0 {
                            continue;
                        }
                        let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
                        let mut line = String::new();
                        loop {
                            line.clear();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                                break;
                            }
                        }
                        paths_bg.lock().unwrap().push(path.clone());
                        let (status, body) = routes
                            .get(&path)
                            .cloned()
                            .unwrap_or_else(|| (404, b"not found".to_vec()));
                        let hdr = format!(
                            "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            paths,
            stop,
            handle: Some(handle),
        }
    }

    fn hit_count(&self) -> usize {
        self.paths.lock().unwrap().len()
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(self.base_url.trim_start_matches("http://"));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut ctx = Sha256Context::new(&SHA256);
    ctx.update(bytes);
    ctx.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn mirror_primary_check_and_sha256_verified_download_skips_github_fallback() {
    let tag = "v99.0.0";
    let asset = "zniff-macos-universal.dmg";
    let payload = b"mirror-verified-dmg-bytes";
    let sums = format!("{}  {asset}\n", sha256_hex(payload));

    let mirror = MockHttpServer::start(HashMap::from([
        (
            "/latest.json".into(),
            (
                200,
                br#"{"tag_name":"v99.0.0","body":"Mirror release notes"}"#.to_vec(),
            ),
        ),
        (
            "/releases.json".into(),
            (
                200,
                br#"[{"tag_name":"v99.0.0","body":"Mirror release notes"}]"#.to_vec(),
            ),
        ),
        (format!("/download/{tag}/{asset}"), (200, payload.to_vec())),
        (
            format!("/download/{tag}/SHA256SUMS"),
            (200, sums.into_bytes()),
        ),
    ]));
    let github_fallback = MockHttpServer::start(HashMap::new());

    let check = check_with_skipped_using(
        Some(&mirror.base_url),
        &format!(
            "{}/repos/vicanso/zniff/releases/latest",
            github_fallback.base_url
        ),
        &format!("{}/repos/vicanso/zniff/releases", github_fallback.base_url),
    );
    assert_eq!(
        check,
        UpdateCheck::Newer {
            version: tag.into(),
            notes: "Mirror release notes".into(),
        }
    );
    assert_eq!(github_fallback.hit_count(), 0);

    let dest_dir = env::temp_dir().join(format!("zniff-mirror-ok-{}", process::id()));
    let _ = fs::remove_dir_all(&dest_dir);
    let path = download_using(
        tag,
        asset,
        &dest_dir,
        Some(&mirror.base_url),
        &format!("{}/download", github_fallback.base_url),
        |_, _| {},
    )
    .expect("verified mirror download");

    assert_eq!(fs::read(&path).unwrap(), payload);
    assert_eq!(github_fallback.hit_count(), 0);
    let _ = fs::remove_dir_all(&dest_dir);
}

#[test]
fn mirror_failure_falls_back_to_github_and_verifies_sha256() {
    let tag = "v99.1.0";
    let asset = "zniff-macos-universal.dmg";
    let payload = b"github-fallback-verified-bytes";
    let sums = format!("{}  {asset}\n", sha256_hex(payload));

    let failing_mirror = MockHttpServer::start(HashMap::from([
        ("/latest.json".into(), (503, b"unavailable".to_vec())),
        ("/releases/latest".into(), (502, b"bad gateway".to_vec())),
        (
            format!("/download/{tag}/{asset}"),
            (404, b"missing".to_vec()),
        ),
    ]));
    let github_fallback = MockHttpServer::start(HashMap::from([
        (
            "/repos/vicanso/zniff/releases/latest".into(),
            (
                200,
                br#"{"tag_name":"v99.1.0","body":"GitHub fallback notes"}"#.to_vec(),
            ),
        ),
        (
            "/repos/vicanso/zniff/releases?per_page=30".into(),
            (
                200,
                br#"[{"tag_name":"v99.1.0","body":"GitHub fallback notes"}]"#.to_vec(),
            ),
        ),
        (format!("/download/{tag}/{asset}"), (200, payload.to_vec())),
        (
            format!("/download/{tag}/SHA256SUMS"),
            (200, sums.into_bytes()),
        ),
    ]));

    let check = check_with_skipped_using(
        Some(&failing_mirror.base_url),
        &format!(
            "{}/repos/vicanso/zniff/releases/latest",
            github_fallback.base_url
        ),
        &format!("{}/repos/vicanso/zniff/releases", github_fallback.base_url),
    );
    assert_eq!(
        check,
        UpdateCheck::Newer {
            version: tag.into(),
            notes: "GitHub fallback notes".into(),
        }
    );

    let dest_dir = env::temp_dir().join(format!("zniff-mirror-fb-{}", process::id()));
    let _ = fs::remove_dir_all(&dest_dir);
    let path = download_using(
        tag,
        asset,
        &dest_dir,
        Some(&failing_mirror.base_url),
        &format!("{}/download", github_fallback.base_url),
        |_, _| {},
    )
    .expect("fallback download succeeds");

    assert_eq!(fs::read(&path).unwrap(), payload);
    assert!(github_fallback.hit_count() >= 4);
    let _ = fs::remove_dir_all(&dest_dir);
}

#[test]
fn tampered_mirror_checksum_rejects_and_removes_temp_files_without_fallback() {
    let tag = "v99.2.0";
    let asset = "zniff-macos-universal.dmg";
    let real_payload = b"legit-bytes";
    let bad_sums = format!("{}  {asset}\n", "0".repeat(64));

    let bad_mirror = MockHttpServer::start(HashMap::from([
        (
            format!("/download/{tag}/{asset}"),
            (200, b"tampered-bytes".to_vec()),
        ),
        (
            format!("/download/{tag}/SHA256SUMS"),
            (200, bad_sums.into_bytes()),
        ),
    ]));
    let valid_fallback = MockHttpServer::start(HashMap::from([
        (
            format!("/download/{tag}/{asset}"),
            (200, real_payload.to_vec()),
        ),
        (
            format!("/download/{tag}/SHA256SUMS"),
            (
                200,
                format!("{}  {asset}\n", sha256_hex(real_payload)).into_bytes(),
            ),
        ),
    ]));

    let dest_dir = env::temp_dir().join(format!("zniff-mirror-badsha-{}", process::id()));
    let _ = fs::remove_dir_all(&dest_dir);
    let err = download_using(
        tag,
        asset,
        &dest_dir,
        Some(&bad_mirror.base_url),
        &format!("{}/download", valid_fallback.base_url),
        |_, _| {},
    )
    .expect_err("tampered mirror checksum must be rejected");

    assert!(err.contains("checksum mismatch"), "unexpected error: {err}");
    assert!(
        !dest_dir.join(format!("{tag}-{asset}")).exists(),
        "unverified asset must be removed from temp dir"
    );
    assert_eq!(
        valid_fallback.hit_count(),
        0,
        "checksum verification failure must fail immediately without masking tampering"
    );
    let _ = fs::remove_dir_all(&dest_dir);
}
