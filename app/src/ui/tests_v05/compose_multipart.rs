//! Headless UI tests for Compose `Raw | Multipart` mode, `curl -F` population,
//! file attachment errors/roundtrip, breakpoint editing, `A -> B` transitions, and `Esc`.

use super::*;
use crate::multipart_build::MultipartPartKind;
use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, NodeId, PressEvent};
use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpListener;

fn find_input_matching(tree: &HeadlessTree, index: usize, needle: &str) -> NodeId {
    tree.live_node_ids()
        .into_iter()
        .filter(|id| {
            tree.kinds.get(id) == Some(&nsh_core::ViewKind::Input)
                && (tree
                    .placeholders
                    .get(id)
                    .is_some_and(|p| p.contains(needle))
                    || tree
                        .labels
                        .get(id)
                        .and_then(|l| l.as_deref())
                        .is_some_and(|l| l.contains(needle)))
        })
        .nth(index)
        .unwrap_or_else(|| panic!("missing input #{index} matching `{needle}`"))
}

fn press_nth_label(
    tree: &mut HeadlessTree,
    core: &mut Core<ApproxTextEngine>,
    exact: &str,
    index: usize,
) -> bool {
    let Some(target) = tree
        .live_node_ids()
        .into_iter()
        .filter(|id| tree.labels.get(id).and_then(|l| l.as_deref()) == Some(exact))
        .nth(index)
    else {
        return false;
    };
    core.component_event(
        target,
        EventKind::Press,
        &EventPayload::Press(PressEvent::default()),
    );
    tree.pump(core);
    true
}

thread_local! {
    static MP_DATA_DIR: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn ComposeMultipartHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("compose-mp");
    let compose = make_compose();
    let selected = signal(None::<u64>);
    let paused = signal(None::<(u64, BreakSide)>);
    compose.composing.set(true);
    compose.method.set("POST".into());
    compose.url.set("https://api.vicanso.dev/raw".into());
    compose.body.set(r#"{"raw":true}"#.into());
    MP_DATA_DIR.with(|slot| *slot.borrow_mut() = Some(controls.hub.ca.dir().to_path_buf()));

    view()
        .w(px(820.0))
        .h(px(720.0))
        .flex_col()
        .child(when(
            move || compose.composing.get(),
            move || compose_box(compose, controls.clone(), selected, paused),
        ))
        .child(
            button()
                .on_press(move |_: &()| {
                    compose.recent.update(|list| {
                        list.push((
                            "GET".into(),
                            "https://api.vicanso.dev/history".into(),
                            "Accept: application/json".into(),
                            String::new(),
                        ));
                    });
                })
                .child(text("ADD_RAW_HISTORY")),
        )
        .child(text(move || {
            let parts = compose.multipart_parts.get();
            let summary: Vec<String> = parts
                .iter()
                .map(|p| {
                    let k = match p.kind {
                        MultipartPartKind::Text => "Text",
                        MultipartPartKind::File => "File",
                    };
                    format!(
                        "{k}:{}:{}:{}:{}",
                        p.name, p.value, p.filename, p.content_type
                    )
                })
                .collect();
            format!(
                "MP|open={}|mode={:?}|method={}|parts={}|rows=[{}]|raw={}|err={}|recent={}|url={}",
                compose.composing.get(),
                compose.body_mode.get(),
                compose.method.get(),
                parts.len(),
                summary.join(","),
                compose.body.get(),
                compose.multipart_error.get(),
                compose.recent.with(Vec::len),
                compose.url.get(),
            )
        }))
}

#[tokio::test]
async fn compose_raw_multipart_mode_switch_add_remove_and_curl_f_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<ComposeMultipartHarness>(Size::new(px(820.0), px(720.0)));
        let dir = MP_DATA_DIR.with(|s| s.borrow().clone().unwrap());
        let _cleanup = TempCleanup(dir);

        assert!(tree.has_text_containing("MP|open=true|mode=Raw|method=POST|parts=0|"));
        assert!(tree.has_text(t(lang, "原文", "Raw")));
        assert!(tree.has_text("Multipart"));

        // Switch Raw -> Multipart: seeds 1 empty row while keeping raw body intact.
        assert!(tree.press_text(&mut core, "Multipart"));
        assert!(tree.has_text_containing("mode=Multipart|method=POST|parts=1|rows=[Text::::]"));
        assert!(tree.has_text_containing("raw={\"raw\":true}"));

        // Edit row 0 name/value, toggle Text -> File, add second row, then remove row 1.
        let name_in = find_input_matching(&tree, 0, t(lang, "字段名", "Field name"));
        tree.set_input_text(&mut core, name_in, EventKind::ChangeText, "avatar", 1);
        assert!(tree.press_text(&mut core, t(lang, "文件", "File")));
        assert!(tree.has_text_containing("rows=[File:avatar:::]"));
        assert!(tree.has_text(t(lang, "选择文件…", "Choose file…")));

        assert!(tree.press_text(&mut core, t(lang, "添加字段", "Add part")));
        assert!(tree.has_text_containing("parts=2|"));
        assert!(press_nth_label(
            &mut tree,
            &mut core,
            t(lang, "移除字段", "Remove part"),
            1
        ));
        assert!(tree.has_text_containing("parts=1|rows=[File:avatar:::]"));

        // Switch Multipart -> Raw -> Multipart preserves both raw body and multipart parts.
        assert!(tree.press_text(&mut core, t(lang, "原文", "Raw")));
        assert!(tree.has_text_containing("mode=Raw|method=POST|parts=1|rows=[File:avatar:::]"));
        assert!(tree.has_text_containing("raw={\"raw\":true}"));
        assert!(tree.press_text(&mut core, "Multipart"));
        assert!(
            tree.has_text_containing("mode=Multipart|method=POST|parts=1|rows=[File:avatar:::]")
        );

        // Paste curl -F into URL input: auto-populates rows and switches to Multipart.
        let url_in = find_input_matching(&tree, 0, "https://");
        let curl_cmd = concat!(
            "curl -X POST https://upload.vicanso.dev/v2/assets ",
            "-H 'X-Env: staging' ",
            "-F 'meta={\"v\":1};type=application/json' ",
            "-F 'pic=@/tmp/hero.png;filename=banner.png;type=image/png' ",
            "--form-string 'note=@keep_literal'"
        );
        tree.set_input_text(&mut core, url_in, EventKind::ChangeText, curl_cmd, 2);
        assert!(tree.has_text_containing(
            "mode=Multipart|method=POST|parts=3|rows=[Text:meta:{\"v\":1}::application/json,File:pic:/tmp/hero.png:banner.png:image/png,Text:note:@keep_literal::]"
        ));
        assert!(tree.has_text_containing("url=https://upload.vicanso.dev/v2/assets"));

        // Paste plain curl -d over dirty multipart state -> resets cleanly to Raw.
        tree.set_input_text(
            &mut core,
            url_in,
            EventKind::ChangeText,
            "curl https://api.vicanso.dev/plain -d '{\"ok\":1}'",
            3,
        );
        assert!(tree.has_text_containing("mode=Raw|method=POST|parts=0|rows=[]"));
        assert!(tree.has_text_containing("raw={\"ok\":1}"));
    }
}

fn spawn_capture_origin() -> (
    u16,
    std::sync::mpsc::Receiver<String>,
    std::thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut header_end = None;
        let mut content_len = 0usize;
        loop {
            let n = stream.read(&mut tmp).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none()
                && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&buf[..pos]);
                for line in head.lines() {
                    if let Some((k, v)) = line.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            if let Some(end) = header_end
                && buf.len() >= end + content_len
            {
                break;
            }
        }
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
        );
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    (port, rx, handle)
}

#[tokio::test]
async fn compose_multipart_missing_file_error_send_roundtrip_and_history_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<ComposeMultipartHarness>(Size::new(px(820.0), px(720.0)));
        let dir = MP_DATA_DIR.with(|s| s.borrow().clone().unwrap());
        let _cleanup = TempCleanup(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("payload.txt");
        std::fs::write(&file_path, b"hello-vicanso-file").unwrap();

        let (port, rx, handle) = spawn_capture_origin();
        let missing_path = dir.join("missing.txt");
        let cmd = format!(
            "curl -F 'field=alpha' -F 'doc=@{}' http://127.0.0.1:{port}/upload",
            missing_path.display()
        );
        let url_in = find_input_matching(&tree, 0, "https://");
        tree.set_input_text(&mut core, url_in, EventKind::ChangeText, &cmd, 1);

        // Missing file prevents sending and displays inline error banner.
        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));
        assert!(tree.has_text_containing(t(
            lang,
            "无法读取第 2 项",
            "Cannot read file for part #2"
        )));
        assert!(rx.try_recv().is_err());

        // Fixing the file path clears the error and sends the multipart body cleanly.
        let path_in = find_input_matching(&tree, 0, t(lang, "本地文件路径", "Local file path"));
        tree.set_input_text(
            &mut core,
            path_in,
            EventKind::ChangeText,
            &file_path.display().to_string(),
            2,
        );
        assert!(tree.has_text_containing("err=|recent=0|"));
        assert!(tree.press_text(&mut core, t(lang, "发送", "Send")));

        let raw_req = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("origin received multipart upload");
        handle.join().unwrap();
        assert!(
            raw_req.starts_with("POST /upload HTTP/1.1\r\n"),
            "{raw_req}"
        );
        assert!(
            raw_req.contains("Content-Type: multipart/form-data; boundary=----zniffFormBoundary"),
            "{raw_req}"
        );
        assert!(
            raw_req.contains("name=\"field\"\r\n\r\nalpha\r\n"),
            "{raw_req}"
        );
        assert!(
            raw_req.contains("name=\"doc\"; filename=\"payload.txt\""),
            "{raw_req}"
        );
        assert!(raw_req.contains("hello-vicanso-file"), "{raw_req}");

        // History recorded the multipart item and clicking a Raw recent item restores Raw mode.
        assert!(tree.has_text_containing("recent=1|"));
        assert!(tree.press_text(&mut core, "ADD_RAW_HISTORY"));
        assert!(tree.press_text(&mut core, t(lang, "最近", "Recent")));
        assert!(tree.press_text(&mut core, "https://api.vicanso.dev/history"));
        assert!(tree.has_text_containing("mode=Raw|method=GET|parts=0|"));
    }
}

fn seed_post_flow(controls: &Controls, host: &str, path: &str, body: &[u8]) -> u64 {
    controls.hub.with_session(|s| {
        let id = s.open(session::FlowDraft {
            protocol: session::Protocol::Http11,
            method: "POST".into(),
            host: host.into(),
            path: path.into(),
            url: format!("https://{host}{path}"),
            request_headers: vec![("Content-Type".into(), "application/json".into())],
        });
        s.append_body(id, Direction::Request, body);
        s.set_response(id, 200, Vec::new(), Some(session::Protocol::Http11));
        s.mark_finished(id);
        id
    })
}

#[component]
fn MultipartTransitionHarness() -> impl IntoElement {
    let lang = TEST_LANG.with(Cell::get);
    provide_base_contexts(lang);
    let controls = make_controls("compose-mp-trans");
    let flow_a = seed_post_flow(&controls, "api.vicanso.dev", "/a", br#"{"a":1}"#);
    let flow_b = seed_post_flow(&controls, "cdn.vicanso.dev", "/b", br#"{"b":2}"#);
    let compose = make_compose();
    let selected = signal(Some(flow_a));
    let paused = signal(None::<(u64, BreakSide)>);
    let shown = make_empty_shown();
    MP_DATA_DIR.with(|slot| *slot.borrow_mut() = Some(controls.hub.ca.dir().to_path_buf()));

    let c_open_a = controls.clone();
    let c_refresh_a = controls.clone();
    let c_switch_b = controls.clone();
    view()
        .w(px(820.0))
        .h(px(720.0))
        .flex_col()
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    button()
                        .on_press(move |_: &()| {
                            selected.set(Some(flow_a));
                            begin_compose(&c_open_a, Some(flow_a), compose);
                        })
                        .child(text("EDIT_A")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            publish_detail_for_controls(
                                &shown,
                                &c_refresh_a,
                                Some(flow_a),
                                lang,
                                None,
                            );
                        })
                        .child(text("REFRESH_A")),
                )
                .child(
                    button()
                        .on_press(move |_: &()| {
                            reset_compose(compose);
                            selected.set(Some(flow_b));
                            begin_compose(&c_switch_b, Some(flow_b), compose);
                        })
                        .child(text("SWITCH_B")),
                ),
        )
        .child(when(
            move || compose.composing.get(),
            move || compose_box(compose, controls.clone(), selected, paused),
        ))
        .child(text(move || {
            format!(
                "TRANS|open={}|sel={:?}|mode={:?}|parts={}|url={}|raw={}",
                compose.composing.get(),
                selected.get(),
                compose.body_mode.get(),
                compose.multipart_parts.with(Vec::len),
                compose.url.get(),
                compose.body.get(),
            )
        }))
}

fn assert_compose_transitions(
    core: &mut Core<ApproxTextEngine>,
    tree: &mut HeadlessTree,
    lang: Lang,
) {
    assert!(tree.press_text(core, "EDIT_A"));
    assert!(tree.has_text_containing("TRANS|open=true|sel=Some(1)|mode=Raw|parts=0|"));

    // Dirty compose on flow A with curl -F.
    let url_in = find_input_matching(tree, 0, "https://");
    tree.set_input_text(
        core,
        url_in,
        EventKind::ChangeText,
        "curl -F 'k=val_a' https://api.vicanso.dev/upload-a",
        1,
    );
    assert!(tree.has_text_containing(
        "TRANS|open=true|sel=Some(1)|mode=Multipart|parts=1|url=https://api.vicanso.dev/upload-a"
    ));

    // A -> A' same-flow refresh must preserve dirty Multipart draft.
    assert!(tree.press_text(core, "REFRESH_A"));
    assert!(tree.has_text_containing(
        "TRANS|open=true|sel=Some(1)|mode=Multipart|parts=1|url=https://api.vicanso.dev/upload-a"
    ));

    // A -> B flow switch resets dirty Multipart state and loads B cleanly in Raw mode.
    assert!(tree.press_text(core, "SWITCH_B"));
    assert!(tree.has_text_containing(
        "TRANS|open=true|sel=Some(2)|mode=Raw|parts=0|url=https://cdn.vicanso.dev/b|raw={\"b\":2}"
    ));

    // Switch B to Multipart, open inner method select, then Esc closes popover first, then compose.
    assert!(tree.press_text(core, "Multipart"));
    assert!(tree.has_text_containing("mode=Multipart|parts=1|"));
    assert!(tree.press_label(core, t(lang, "选择 HTTP 方法", "Pick HTTP method")));
    assert!(tree.has_text("PATCH"));
    assert!(tree.press_escape(core, false));
    assert!(!tree.has_text("PATCH"));
    assert!(tree.has_text_containing("TRANS|open=true|sel=Some(2)|mode=Multipart|parts=1|"));

    assert!(tree.press_escape(core, false));
    assert!(tree.has_text_containing("TRANS|open=false|sel=Some(2)|mode=Raw|parts=0|"));
    assert!(!tree.has_text(t(lang, "添加字段", "Add part")));
}

#[tokio::test]
async fn compose_multipart_dirty_a_to_b_refresh_and_escape_zh_en() {
    for lang in [Lang::Zh, Lang::En] {
        TEST_LANG.set(lang);
        let (mut core, mut tree) =
            mount_desktop::<MultipartTransitionHarness>(Size::new(px(820.0), px(720.0)));
        let dir = MP_DATA_DIR.with(|s| s.borrow().clone().unwrap());
        let _cleanup = TempCleanup(dir);
        assert_compose_transitions(&mut core, &mut tree, lang);
    }
}

thread_local! {
    static BREAK_CTX: std::cell::RefCell<Option<(Arc<Controls>, u64)>> =
        const { std::cell::RefCell::new(None) };
}

#[component]
fn BreakMultipartHarness() -> impl IntoElement {
    provide_base_contexts(Lang::En);
    let (controls, flow_id) = BREAK_CTX.with(|c| c.borrow().clone().unwrap());
    let compose = make_compose();
    let selected = signal(Some(flow_id));
    let paused = signal(Some((flow_id, BreakSide::Request)));
    begin_compose(&controls, Some(flow_id), compose);
    switch_compose_body_mode(compose, ComposeBodyMode::Multipart);
    let row_id = compose.multipart_parts.with_untracked(|rows| rows[0].id);
    update_multipart_part(compose, row_id, |r| {
        r.name = "token".into();
        r.value = "vicanso-secret".into();
    });
    let c_cont = controls.clone();
    view()
        .w(px(820.0))
        .h(px(620.0))
        .flex_col()
        .child(when(
            move || compose.composing.get(),
            move || compose_box(compose, controls.clone(), selected, paused),
        ))
        .child(
            button()
                .on_press(move |_: &()| continue_break(&c_cont, compose, selected, paused))
                .child(text("DO_CONTINUE")),
        )
        .child(text(move || {
            format!(
                "BRK|open={}|mode={:?}",
                compose.composing.get(),
                compose.body_mode.get()
            )
        }))
}

async fn send_proxy_break_request(proxy_addr: std::net::SocketAddr, origin_port: u16) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut client = tokio::net::TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!(
        "POST http://127.0.0.1:{origin_port}/break-upload HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\ninit"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&resp).into_owned()
}

#[tokio::test]
async fn compose_multipart_breakpoint_continue_builds_payload_and_content_type() {
    let controls = make_controls("compose-mp-break");
    let _cleanup = TempCleanup(controls.hub.ca.dir().to_path_buf());
    controls.hub.set_rules("break 127.0.0.1/break-upload");
    controls.hub.set_breaks_enabled(true);

    let (origin_port, rx, handle) = spawn_capture_origin();
    let capture =
        crate::proxy::Capture::spawn(Arc::clone(&controls.hub), "127.0.0.1:0".parse().unwrap())
            .unwrap();
    let client_task = tokio::spawn(send_proxy_break_request(capture.addr, origin_port));

    let flow_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some((id, BreakSide::Request)) = controls.hub.paused() {
                return id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("request breakpoint paused");

    BREAK_CTX.with(|c| *c.borrow_mut() = Some((controls.clone(), flow_id)));
    let (mut core, mut tree) =
        mount_desktop::<BreakMultipartHarness>(Size::new(px(820.0), px(620.0)));
    assert!(tree.has_text("BRK|open=true|mode=Multipart"));
    assert!(tree.press_text(&mut core, "DO_CONTINUE"));
    assert!(tree.has_text("BRK|open=false|mode=Raw"));

    let client_resp = client_task.await.unwrap();
    assert!(client_resp.contains("200 OK"), "{client_resp}");
    let raw_req = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("origin received broken multipart request");
    handle.join().unwrap();
    assert!(
        raw_req.contains("Content-Type: multipart/form-data; boundary=----zniffFormBoundary"),
        "{raw_req}"
    );
    assert!(
        raw_req.contains("name=\"token\"\r\n\r\nvicanso-secret\r\n"),
        "{raw_req}"
    );
    capture.stop();
}
