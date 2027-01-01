use std::time::{Duration, SystemTime};

use super::filter_terms::bytes_contain;
use super::spill::sweep_orphan_spill_dirs;
use super::*;

fn draft(host: &str) -> FlowDraft {
    FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: host.into(),
        path: "/".into(),
        url: format!("http://{host}/"),
        request_headers: vec![("Host".into(), host.into())],
    }
}

#[test]
fn large_bodies_spill_to_ring_segments_and_hydrate_or_expire() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    // inline_cap = 1024 B, segment_cap = 4096 B, max_segments = 2, ttl = 60s
    let mut session = Session::with_spill_limits(1024, 4096, 2, Duration::from_secs(60));

    // 1. Small body (<= 1024 B) stays inline in RAM.
    let small = session.open(draft("small.test"));
    session.append_body(small, Direction::Response, b"small-inline-json");
    session.mark_finished_at(small, now);
    assert!(session.get(small).unwrap().response_spill.is_none());
    assert_eq!(
        session.get(small).unwrap().response_body,
        b"small-inline-json"
    );

    // 2. Large body (> 1024 B) spills to segment #1 on mark_finished, freeing RAM.
    let first_large = session.open(draft("bundle1.test"));
    let mut payload1 = vec![b'a'; 3000];
    payload1.extend_from_slice(b"-needle-one");
    session.append_body(first_large, Direction::Response, &payload1);
    let ram_before = session.memory_bytes();
    assert!(ram_before >= payload1.len());
    session.mark_finished_at(first_large, now);
    assert!(session.memory_bytes() < ram_before - 2000);
    assert!(session.get(first_large).unwrap().response_body.is_empty());
    assert!(session.get(first_large).unwrap().response_spill.is_some());

    // Hydrated flow restores the full spilled payload and `body:` search still matches it.
    let hydrated1 = session.hydrated(first_large).unwrap();
    assert_eq!(hydrated1.response_body, payload1);
    assert_eq!(hydrated1.response_expired(), None);
    assert_eq!(session.ids_matching("body:needle-one"), vec![first_large]);

    // 3. Pinning promotes a spilled body back to inline memory so it survives rotation.
    let pinned_large = session.open(draft("pinned.test"));
    let payload_pin = vec![b'p'; 3000];
    session.append_body(pinned_large, Direction::Response, &payload_pin);
    session.mark_finished_at(pinned_large, now);
    assert!(session.get(pinned_large).unwrap().response_spill.is_some());
    assert!(session.set_pinned(pinned_large, true));
    assert!(session.get(pinned_large).unwrap().response_spill.is_none());
    assert_eq!(session.get(pinned_large).unwrap().response_body.len(), 3000);

    // 4. Write two more large bodies to force segment #1 out of the 2-segment ring.
    let second_large = session.open(draft("bundle2.test"));
    session.append_body(second_large, Direction::Response, &vec![b'b'; 3000]);
    session.mark_finished_at(second_large, now + Duration::from_secs(1));

    let third_large = session.open(draft("bundle3.test"));
    session.append_body(third_large, Direction::Response, &vec![b'c'; 3000]);
    session.mark_finished_at(third_large, now + Duration::from_secs(2));

    // `first_large` row and metadata remain in the session, while its spilled body is marked expired.
    let expired1 = session.hydrated(first_large).unwrap();
    assert_eq!(expired1.host, "bundle1.test");
    assert!(expired1.response_body.is_empty());
    assert_eq!(expired1.response_expired(), Some(payload1.len()));
    // Pinned flow and newer segments remain intact.
    assert_eq!(
        session.hydrated(pinned_large).unwrap().response_body,
        payload_pin
    );
    assert_eq!(
        session.hydrated(third_large).unwrap().response_body.len(),
        3000
    );

    // 5. Periodic TTL GC expires remaining segments after 60s.
    assert!(session.gc_spill(now + Duration::from_secs(120)));
    let expired3 = session.hydrated(third_large).unwrap();
    assert!(expired3.response_body.is_empty());
    assert_eq!(expired3.response_expired(), Some(3000));
    // Pinned flow is still in memory.
    assert_eq!(
        session.hydrated(pinned_large).unwrap().response_body,
        payload_pin
    );
}

#[test]
fn orphan_spill_dirs_sweep_and_unix_segments_unlink_on_open() {
    assert_eq!(INLINE_BODY_CAP, 16 * 1024);
    let base = std::env::temp_dir().join(format!("zniff-spill-test-{}", std::process::id()));
    let empty_orphan = base.join("99999999-1");
    let stale_orphan = base.join("99999999-2");
    let own_dir = base.join(format!("{}-1", std::process::id()));
    std::fs::create_dir_all(&empty_orphan).unwrap();
    std::fs::create_dir_all(&stale_orphan).unwrap();
    std::fs::write(stale_orphan.join("seg-000001.dat"), b"stale").unwrap();
    std::fs::create_dir_all(&own_dir).unwrap();
    std::fs::write(own_dir.join("seg-000001.dat"), b"active").unwrap();

    let future = crate::clock::now() + Duration::from_secs(3600);
    sweep_orphan_spill_dirs(&base, future, Duration::from_secs(60));
    assert!(!empty_orphan.exists());
    assert!(!stale_orphan.exists());
    assert!(own_dir.exists());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn bidirectional_large_bodies_spill_and_hydrate_correctly() {
    let mut session = Session::with_spill_limits(1024, 64 * 1024, 4, Duration::from_secs(60));
    let id = session.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "storage.test".into(),
        path: "/upload".into(),
        url: "http://storage.test/upload".into(),
        request_headers: vec![("Content-Type".into(), "application/octet-stream".into())],
    });

    // Request body: 2048 bytes (> 1024 limit) containing unique keyword
    let mut req_payload = vec![b'A'; 2048];
    req_payload[100..115].copy_from_slice(b"UNIQUE_REQ_MARK");
    assert!(!session.append_body(id, Direction::Request, &req_payload));

    session.set_response(
        id,
        200,
        vec![("Content-Type".into(), "text/plain".into())],
        None,
    );

    // Response body: 4096 bytes (> 1024 limit) containing unique keyword
    let mut res_payload = vec![b'B'; 4096];
    res_payload[200..215].copy_from_slice(b"UNIQUE_RES_MARK");
    assert!(!session.append_body(id, Direction::Response, &res_payload));

    // Before mark_finished, in-memory bodies are present and spill refs are None
    {
        let raw_flow = session.get(id).unwrap();
        assert_eq!(raw_flow.request_body.len(), 2048);
        assert_eq!(raw_flow.response_body.len(), 4096);
        assert!(raw_flow.request_spill.is_none());
        assert!(raw_flow.response_spill.is_none());
    }

    // Mark finished triggers spill of both request and response to segment file
    session.mark_finished(id);

    {
        let raw_flow = session.get(id).unwrap();
        // In-memory vectors should be freed
        assert!(raw_flow.request_body.is_empty());
        assert!(raw_flow.response_body.is_empty());
        assert!(raw_flow.request_spill.is_some());
        assert!(raw_flow.response_spill.is_some());
    }

    // Hydration reloads both bodies from disk
    let hydrated = session.hydrated(id).unwrap();
    assert_eq!(hydrated.request_body, req_payload);
    assert_eq!(hydrated.response_body, res_payload);

    // Body matching can search both request and response spilled content
    assert_eq!(session.ids_matching("body:UNIQUE_REQ_MARK"), vec![id]);
    assert_eq!(session.ids_matching("body:UNIQUE_RES_MARK"), vec![id]);
    assert!(session.ids_matching("body:NON_EXISTENT_MARK").is_empty());
}

#[test]
fn begin_finish_keeps_inline_body_readable_and_respects_concurrent_pin() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));

    // Case 1: concurrent read + filter during out-of-lock flush window sees full bodies,
    // and commit_finish subsequently spills & frees inline memory.
    let id = session.open(draft("race.test"));
    let mut req = vec![b'q'; 1500];
    req.extend_from_slice(b"-REQ_WINDOW");
    let mut res = vec![b's'; 2200];
    res.extend_from_slice(b"-RES_WINDOW");
    session.append_body(id, Direction::Request, &req);
    session.set_response(id, 200, Vec::new(), None);
    session.append_body(id, Direction::Response, &res);
    let mem_before = session.memory_bytes();

    let pending = session.begin_finish(id, now);
    // Before flush/commit: hydrated() and body: filter still see inline bytes!
    let during = session.hydrated(id).unwrap();
    assert_eq!(during.request_body, req);
    assert_eq!(during.response_body, res);
    assert_eq!(session.ids_matching("body:REQ_WINDOW"), vec![id]);
    assert_eq!(session.ids_matching("body:RES_WINDOW"), vec![id]);

    let written = pending.flush();
    session.commit_finish(id, written);
    assert!(session.get(id).unwrap().request_body.is_empty());
    assert!(session.get(id).unwrap().response_body.is_empty());
    assert!(session.get(id).unwrap().request_spill.is_some());
    assert!(session.get(id).unwrap().response_spill.is_some());
    assert!(session.memory_bytes() + req.len() + res.len() <= mem_before + 64);
    let after = session.hydrated(id).unwrap();
    assert_eq!(after.request_body, req);
    assert_eq!(after.response_body, res);

    // Case 2: pinning the flow between begin_finish and commit_finish keeps inline bytes
    // in RAM and does NOT attach SpillRef.
    let pinned_id = session.open(draft("pin-window.test"));
    let pin_body = vec![0xabu8; 1800];
    session.set_response(pinned_id, 200, Vec::new(), None);
    session.append_body(pinned_id, Direction::Response, &pin_body);
    let mem_pinned = session.memory_bytes();

    let pending_pin = session.begin_finish(pinned_id, now);
    assert!(session.set_pinned(pinned_id, true));
    let written_pin = pending_pin.flush();
    session.commit_finish(pinned_id, written_pin);

    let raw_pinned = session.get(pinned_id).unwrap();
    assert!(raw_pinned.pinned);
    assert_eq!(raw_pinned.response_body, pin_body);
    assert!(raw_pinned.response_spill.is_none());
    assert_eq!(session.memory_bytes(), mem_pinned);
}

#[test]
fn finish_spill_drops_buffer_on_flush_and_commit_rejects_same_len_mutation() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut session = Session::with_spill_limits(512, 64 * 1024, 4, Duration::from_secs(60));
    let id = session.open(draft("api.vicanso.dev"));
    let original = vec![b'a'; 1024];
    session.set_response(id, 200, Vec::new(), None);
    session.append_body(id, Direction::Response, &original);

    let pending = session.begin_finish(id, now);
    assert_eq!(pending.writes.len(), 1);
    assert!(pending.writes[0].data.is_some());
    let written = pending.flush();
    assert_eq!(written.len(), 1);
    assert!(written[0].1);
    assert!(written[0].0.data.is_none());

    // Case A: mutating the response body to a different payload of the exact same length
    // before commit_finish; the rev guard must reject the stale spill ref.
    let replacement = vec![b'b'; 1024];
    session.replace_response(id, 200, Vec::new(), replacement.clone());
    session.commit_finish(id, written);
    assert_eq!(session.hydrated(id).unwrap().response_body, replacement);

    // Case B: bumping rev while the reservation is still at segment tail rewinds the
    // tail reservation and leaves the inline body unspilled.
    let id2 = session.open(draft("api2.vicanso.dev"));
    let original2 = vec![b'c'; 1024];
    session.set_response(id2, 200, Vec::new(), None);
    session.append_body(id2, Direction::Response, &original2);
    let pending2 = session.begin_finish(id2, now);
    let tail_before = session.spill.segments.back().unwrap().len;
    let written2 = pending2.flush();
    assert!(session.set_comment(id2, "edited before commit"));
    session.commit_finish(id2, written2);
    let tail_after = session.spill.segments.back().unwrap().len;
    assert_eq!(tail_after, tail_before - 1024);
    let flow2 = session.get(id2).unwrap();
    assert_eq!(flow2.response_body, original2);
    assert!(flow2.response_spill.is_none());
}

#[test]
fn bytes_contain_and_arc_spill_readers_handle_binary_and_dropped_segments() {
    assert!(bytes_contain(b"\xff\x00HelloWorld\xfe", "helloworld"));
    assert!(bytes_contain(b"\xff\x00HelloWorld\xfe", "HELLOWORLD"));
    assert!(bytes_contain(b"\xff\xe8\xae\xa2\xe5\x8d\x95\xfe", "订单"));
    assert!(bytes_contain(b"prefix-TOKEN", "token"));
    assert!(bytes_contain(b"T", "t"));
    assert!(bytes_contain(b"any", ""));
    assert!(!bytes_contain(b"\x80\x81\x82", "abc"));
    assert!(!bytes_contain(b"ab", "abc"));

    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut session = Session::with_spill_limits(256, 64 * 1024, 4, Duration::from_secs(60));
    let mut payload = vec![0xffu8; 512];
    payload.extend_from_slice(b"Binary_Needle_42");
    payload.extend_from_slice(&[0xfe, 0x00, 0x80]);

    let id = session.open(draft("bin.vicanso.dev"));
    session.set_response(id, 200, Vec::new(), None);
    session.append_body(id, Direction::Response, &payload);
    let written = session.begin_finish(id, now).flush();
    session.commit_finish(id, written);
    assert!(session.get(id).unwrap().response_spill.is_some());

    // Plan a filter and hold the SpillIo reader across session.clear(); Arc<File> keeps
    // the underlying descriptor valid until the out-of-lock read finishes.
    let plan = session.plan_filter("body:binary_needle_42");
    session.clear();
    assert_eq!(
        plan.finish()
            .into_iter()
            .map(|(fid, _)| fid)
            .collect::<Vec<_>>(),
        vec![id]
    );
}
