//! End-to-end QuickJS TypeScript SDK integration tests executed via `crate::script_runtime`
//! against `<data_dir>/scripts/*.tsx|*.ts` (`zniff/script`).

use std::{collections::BTreeMap, fs, io::Write, path::PathBuf, sync::Arc, time::UNIX_EPOCH};

use crate::ca::Ca;
use crate::hook_codec_crypto::{aes_gcm_encrypt, hex_encode_bytes};
use crate::proxy::{Hub, HubDesktopExt, new_desktop_hub};
use crate::script_action::{
    ScriptInspectInput, ScriptRequestInput, ScriptRequestOutcome, ScriptResponseInput,
};
use crate::script_runtime::{
    eval_action_script_async, eval_inspect_script_async, eval_request_script_async,
    eval_response_script_async,
};
use crate::script_spec::{
    PreviewCardNode, PreviewTone, ScriptConfig, TextSizeTier, ZNIFF_SCRIPT_DTS,
};
use crate::script_store::{
    ensure_script_types, resolve_script_by_id, save_script_file, scripts_dir,
};
use crate::session::{Direction, FlowDraft, Protocol};

struct TempSdkDir(PathBuf);

impl TempSdkDir {
    fn new(tag: &str) -> Self {
        let nanos = crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("zniff-sdk-{tag}-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("mkdir");
        Self(path)
    }

    fn write(&self, file_name: &str, source: &str) {
        save_script_file(&self.0, file_name, source).expect("save script");
    }

    fn hub(&self) -> Arc<Hub> {
        Arc::new(new_desktop_hub(Arc::new(Ca::open(&self.0).expect("open ca"))).expect("hub"))
    }
}

impl Drop for TempSdkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn hdr<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn b64u(raw: &[u8]) -> String {
    crate::session::base64_encode(raw)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

fn sample_proto_wire() -> Vec<u8> {
    let varint = |mut v: u64, out: &mut Vec<u8>| loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 0x80 });
        if v == 0 {
            break;
        }
    };
    let ld = |f: u32, data: &[u8], out: &mut Vec<u8>| {
        varint((u64::from(f) << 3) | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    };
    let mut nested = Vec::new();
    ld(1, b"auth-ok", &mut nested);
    let mut proto = Vec::new();
    ld(1, b"rpc.vicanso.dev", &mut proto);
    varint(2 << 3, &mut proto);
    varint(2026, &mut proto);
    ld(3, &nested, &mut proto);
    ld(4, b"alpha", &mut proto);
    ld(4, b"beta", &mut proto);
    proto
}

async fn run_req(
    dir: &TempSdkDir,
    hub: &Hub,
    cfg: &[ScriptConfig],
    script: &str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Vec<(String, String)> {
    let resolved = resolve_script_by_id(&dir.0, cfg, script).unwrap();
    let input = ScriptRequestInput {
        flow_id: 1,
        method: "POST".into(),
        scheme: "https".into(),
        host: "api.vicanso.dev".into(),
        url: "https://api.vicanso.dev/v1/api".into(),
        path: "/v1/api".into(),
        headers,
        body,
    };
    match eval_request_script_async(hub.hook_session_host(), resolved, input)
        .await
        .expect("onRequest succeeds")
    {
        ScriptRequestOutcome::Mutate {
            headers: Some(h), ..
        } => h,
        other => panic!("expected Mutate headers, got {other:?}"),
    }
}

#[tokio::test]
async fn compression_roundtrips_through_script_runtime() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("compress");
    let hub = dir.hub();
    let plain = br#"{"host":"api.vicanso.dev","codec":"all-formats"}"#;
    let mut br_body = Vec::new();
    brotli::CompressorWriter::new(&mut br_body, 4096, 5, 22)
        .write_all(plain)
        .unwrap();
    dir.write(
        "compress.tsx",
        r#"import type { ResponseContext, ResponseResult } from "zniff/script";
export const meta = { match: "*.vicanso.dev", timeoutMs: 500 };
export function onResponse(ctx: ResponseContext): ResponseResult {
  const s = zniff.codec.utf8Decode(zniff.codec.brotliDecompress(ctx.body));
  const gz = zniff.codec.utf8Decode(zniff.codec.gunzip(zniff.codec.gzip(s)));
  const fl = zniff.codec.utf8Decode(zniff.codec.inflate(zniff.codec.deflate(s)));
  const zl = zniff.codec.utf8Decode(zniff.codec.zlibDecompress(zniff.codec.zlibCompress(s)));
  const z1 = zniff.codec.utf8Decode(zniff.codec.zstdDecompress(zniff.codec.zstdCompress(s)));
  const z6 = zniff.codec.utf8Decode(zniff.codec.zstdDecompress(zniff.codec.zstdCompress(s, 6)));
  const ok = gz === s && fl === s && zl === s && z1 === s && z6 === s;
  return { headers: [...ctx.headers, ["X-All-Codec", ok ? "ok" : "fail"]], body: s };
}"#,
    );
    let resolved = resolve_script_by_id(&dir.0, &[], "@compress").unwrap();
    let res = eval_response_script_async(
        hub.hook_session_host(),
        resolved,
        ScriptResponseInput {
            flow_id: 1,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/compressed".into(),
            url: "https://api.vicanso.dev/v1/compressed".into(),
            status: 200,
            headers: vec![("Content-Encoding".into(), "br".into())],
            body: br_body,
        },
    )
    .await
    .expect("onResponse compression succeeds");
    assert_eq!(hdr(&res.headers.unwrap(), "x-all-codec"), Some("ok"));
    assert_eq!(res.body.as_deref(), Some(plain.as_slice()));
}

#[tokio::test]
async fn url_form_jwt_crc32_inspection_through_script_runtime() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("inspect-codec");
    let hub = dir.hub();
    dir.write(
        "inspect-codec.ts",
        r#"import type { RequestContext, RequestResult } from "zniff/script";
export const meta = { match: "*.vicanso.dev", timeoutMs: 500 };
export function onRequest(ctx: RequestContext): RequestResult {
  const auth = ctx.header("authorization") ?? "";
  const jwt = zniff.codec.jwtDecode(auth);
  const pairs = zniff.codec.formUrlDecode("?" + zniff.codec.utf8Decode(ctx.body));
  const formArr = zniff.codec.formUrlEncode(pairs);
  const formObj = zniff.codec.formUrlEncode({ user: "alice@vicanso.dev", note: "hello world!" });
  const encodedUrl = zniff.codec.base64UrlEncode(new Uint8Array([0xfb, 0xff, 0xbf]));
  const ok = jwt !== null && zniff.codec.jwtDecode("broken.jwt") === null && formArr === formObj
    && zniff.codec.urlEncode("https://api.vicanso.dev/a b") === "https%3A%2F%2Fapi.vicanso.dev%2Fa%20b"
    && zniff.codec.urlDecode("a+b%20c") === "a+b c"
    && encodedUrl === "-_-_" && zniff.codec.hexEncode(zniff.codec.base64UrlDecode(encodedUrl)) === "fbffbf"
    && zniff.codec.crc32("123456789") === 0xCBF43926;
  return { headers: [...ctx.headers, ["X-Jwt-Sub", String(jwt?.payload?.sub ?? "")],
    ["X-Jwt-Sig", jwt?.signatureHex ?? ""], ["X-Form-Enc", formArr], ["X-Codec-Ok", ok ? "yes" : "no"]] };
}"#,
    );
    let jwt = format!(
        "Bearer {}.{}.{}",
        b64u(br#"{"alg":"HS256","typ":"JWT"}"#),
        b64u(br#"{"iss":"auth.vicanso.dev","sub":"u-vicanso"}"#),
        b64u(&[0xca, 0xfe, 0xba, 0xbe])
    );
    let hdrs = run_req(
        &dir,
        &hub,
        &[],
        "inspect-codec.ts",
        vec![("Authorization".into(), jwt)],
        b"user=alice%40vicanso.dev&note=hello+world%21".to_vec(),
    )
    .await;
    for (k, v) in [
        ("x-jwt-sub", "u-vicanso"),
        ("x-jwt-sig", "cafebabe"),
        ("x-codec-ok", "yes"),
        ("x-form-enc", "user=alice%40vicanso.dev&note=hello+world%21"),
    ] {
        assert_eq!(hdr(&hdrs, k), Some(v), "{k}");
    }
}

#[tokio::test]
async fn api_request_resigning_through_script_runtime() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("resign");
    let hub = dir.hub();
    dir.write(
        "resign.ts",
        r#"import type { RequestContext, RequestResult } from "zniff/script";
export const meta = { match: "*.vicanso.dev", timeoutMs: 500 };
export function onRequest(ctx: RequestContext): RequestResult {
  const s = ctx.vars.secret, h256 = zniff.crypto.hmacSha256Hex(s, ctx.body);
  const tsOk = zniff.crypto.timingSafeEqual(h256, h256) && !zniff.crypto.timingSafeEqual(h256, "0000");
  return { headers: [...ctx.headers,
    ["X-Md5", zniff.crypto.md5Hex(ctx.body)], ["X-Sha1", zniff.crypto.sha1Hex(ctx.body)],
    ["X-Sha256", zniff.crypto.sha256Hex(ctx.body)], ["X-Sha384", zniff.crypto.sha384Hex(ctx.body)],
    ["X-Sha512", zniff.crypto.sha512Hex(ctx.body)], ["X-Hmac-Md5", zniff.crypto.hmacMd5Hex(s, ctx.body)],
    ["X-Hmac-Sha1", zniff.crypto.hmacSha1Hex(s, ctx.body)], ["X-Hmac-Sha256", h256],
    ["X-Hmac-Sha512", zniff.crypto.hmacSha512Hex(s, ctx.body)], ["X-Timing-Safe", tsOk ? "ok" : "bad"]] };
}"#,
    );
    let cfg = vec![ScriptConfig {
        id: "resign".into(),
        enabled: true,
        vars: BTreeMap::from([("secret".into(), "Jefe".into())]),
    }];
    let hdrs = run_req(&dir, &hub, &cfg, "resign.ts", vec![], b"abc".to_vec()).await;
    assert_eq!(
        hdr(&hdrs, "x-md5"),
        Some("900150983cd24fb0d6963f7d28e17f72")
    );
    assert_eq!(
        hdr(&hdrs, "x-sha1"),
        Some("a9993e364706816aba3e25717850c26c9cd0d89d")
    );
    assert_eq!(
        hdr(&hdrs, "x-sha256"),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    for (k, len) in [
        ("x-sha384", 96),
        ("x-sha512", 128),
        ("x-hmac-md5", 32),
        ("x-hmac-sha1", 40),
        ("x-hmac-sha256", 64),
        ("x-hmac-sha512", 128),
    ] {
        assert_eq!(hdr(&hdrs, k).map(str::len), Some(len), "{k}");
    }
    assert_eq!(hdr(&hdrs, "x-timing-safe"), Some("ok"));
}

#[tokio::test]
async fn payload_crypto_and_kdf_through_script_runtime() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("kdf-cbc");
    let hub = dir.hub();
    dir.write(
        "kdf.ts",
        r#"import type { ActionContext, ActionResult } from "zniff/script";
export function onAction(ctx: ActionContext): ActionResult {
  const pt = "host=api.vicanso.dev&action=transfer";
  const pbKey = zniff.crypto.pbkdf2Sha256("vicanso-pass", "salt-1", 1000, 32);
  const hk = zniff.crypto.hkdfSha256(pbKey, "", "cbc-key-iv", 32), iv = hk.slice(16, 32);
  const p128S = zniff.crypto.aes128CbcDecrypt("0123456789abcdef", iv, zniff.crypto.aes128CbcEncrypt("0123456789abcdef", iv, pt));
  const p128B = zniff.crypto.aes128CbcDecrypt(hk.slice(0, 16), iv, zniff.crypto.aes128CbcEncrypt(hk.slice(0, 16), iv, pt));
  const p256S = zniff.crypto.aes256CbcDecrypt("0123456789abcdef0123456789abcdef", iv, zniff.crypto.aes256CbcEncrypt("0123456789abcdef0123456789abcdef", iv, pt));
  const p256B = zniff.crypto.aes256CbcDecrypt(pbKey, iv, zniff.crypto.aes256CbcEncrypt(pbKey, iv, pt));
  const n12 = zniff.crypto.randomBytes(12);
  const chPt = zniff.crypto.chacha20Poly1305Decrypt(pbKey, n12, zniff.crypto.chacha20Poly1305Encrypt(pbKey, n12, pt, "api.vicanso.dev"), "api.vicanso.dev");
  const u1 = zniff.crypto.uuidV4(), u2 = zniff.crypto.uuidV4();
  const re = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
  const ok = [p128S, p128B, p256S, p256B, chPt].every(b => zniff.codec.utf8Decode(b) === pt)
    && n12.length === 12 && re.test(u1) && re.test(u2) && u1 !== u2;
  return { summary: `action:${ctx.filter}:${ok ? "ok" : "fail"}:${u1}` };
}"#,
    );
    let report = eval_action_script_async(
        &dir.0,
        &[],
        hub.hook_session_host(),
        "@kdf.ts",
        "vicanso",
        None,
    )
    .await
    .expect("onAction kdf & encryption succeeds");
    assert!(
        report.summary.starts_with("action:vicanso:ok:"),
        "{}",
        report.summary
    );
}

#[tokio::test]
async fn encrypted_compressed_protobuf_inspect_and_frozen_sdk() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("proto-inspect");
    let hub = dir.hub();
    ensure_script_types(&dir.0).expect("write zniff-script.d.ts");
    let compressed = zstd::stream::encode_all(sample_proto_wire().as_slice(), 3).unwrap();
    let (key, nonce) = ([0x5a_u8; 32], [0x9c_u8; 12]);
    let enc = aes_gcm_encrypt(
        &ring::aead::AES_256_GCM,
        &key,
        &nonce,
        &compressed,
        b"rpc.vicanso.dev",
    )
    .unwrap();
    dir.write(
        "proto-inspect.tsx",
        r#"import type { InspectContext, InspectResult } from "zniff/script";
import { Section, KeyValue, Badge, Code } from "zniff/script";
export const meta = { name: "Proto Inspect", match: "rpc.vicanso.dev", timeoutMs: 500 };
export function inspect(ctx: InspectContext): InspectResult {
  const frozen = Object.isFrozen(zniff) && Object.isFrozen(zniff.flows)
    && Object.isFrozen(zniff.codec) && Object.isFrozen(zniff.crypto);
  let writeBlocked = false;
  const mutableCodec: any = zniff.codec;
  try { mutableCodec.gzip = null; } catch { writeBlocked = true; }
  const raw = zniff.crypto.aes256GcmDecrypt(
    zniff.codec.hexDecode(ctx.vars.key_hex), zniff.codec.hexDecode(ctx.vars.nonce_hex), ctx.res.body, ctx.host);
  const wire = zniff.codec.protobufDecodeWire(zniff.codec.zstdDecompress(raw));
  return {
    response: {
      view: (
        <Section title="Protobuf 载荷">
          <Badge tone={frozen && writeBlocked ? "ok" : "danger"}>{frozen && writeBlocked ? "SDK FROZEN" : "MUTABLE"}</Badge>
          <KeyValue label="Service" value={String(wire["1"])} />
          <KeyValue label="Version" value={String(wire["2"])} />
          <Code language="json">{JSON.stringify(wire)}</Code>
        </Section>
      ),
    },
  };
}"#,
    );
    let cfg = vec![ScriptConfig {
        id: "proto-inspect".into(),
        enabled: true,
        vars: BTreeMap::from([
            ("key_hex".into(), hex_encode_bytes(&key)),
            ("nonce_hex".into(), hex_encode_bytes(&nonce)),
        ]),
    }];
    let resolved = resolve_script_by_id(&dir.0, &cfg, "proto-inspect").unwrap();
    let inspected = eval_inspect_script_async(
        hub.hook_session_host(),
        resolved,
        Arc::new(ScriptInspectInput {
            flow_id: 77,
            protocol: "HTTP/1.1".into(),
            method: "POST".into(),
            host: "rpc.vicanso.dev".into(),
            path: "/rpc.User/Get".into(),
            url: "https://rpc.vicanso.dev/rpc.User/Get".into(),
            status: Some(200),
            error: None,
            elapsed_ms: Some(12),
            req_headers: vec![],
            req_body: vec![],
            res_body: enc,
            res_headers: vec![("Content-Type".into(), "application/x-protobuf".into())],
        }),
    )
    .await
    .expect("inspect protobuf wire succeeds");
    let PreviewCardNode::Section {
        title, children, ..
    } = &inspected.response[0]
    else {
        panic!("expected Section")
    };
    assert_eq!(title, "Protobuf 载荷");
    assert!(matches!(
        &children[0],
        PreviewCardNode::Badge { tone: PreviewTone::Ok, text, .. } if text == "SDK FROZEN"
    ));
    assert!(matches!(
        &children[1],
        PreviewCardNode::KeyValue { label, value, .. } if label == "Service" && value == "rpc.vicanso.dev"
    ));
    assert!(matches!(
        &children[3],
        PreviewCardNode::Code { code, .. } if code.contains("auth-ok") && code.contains("beta")
    ));
}

#[tokio::test]
async fn dollar_shorthand_aliases_frozen_zniff_sdk_across_roles() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("dollar-sdk");
    let hub = dir.hub();
    let dts_path = ensure_script_types(&dir.0).expect("write zniff-script.d.ts");
    let dts = fs::read_to_string(dts_path).expect("read zniff-script.d.ts");
    assert_eq!(dts, ZNIFF_SCRIPT_DTS);
    assert!(dts.contains("export const $: ZniffSdk;"));
    assert!(dts.contains("  const $: ZniffSdk;\n  const zniff: ZniffSdk;"));
    assert!(dts.contains("declare module \"zniff/script\" {\n  export {\n    $,\n    zniff,"));

    let flow_id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "POST".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/items".into(),
        url: "https://api.vicanso.dev/v1/items".into(),
        request_headers: vec![("X-Origin".into(), "sdk-test".into())],
    });
    hub.append_body_bytes_for_test(flow_id, Direction::Request, br#"{"item":"tea"}"#);
    hub.set_response_for_test(
        flow_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    hub.append_body_bytes_for_test(flow_id, Direction::Response, br#"{"ok":true}"#);
    hub.mark_finished(flow_id);

    dir.write(
        "dollar-alias.tsx",
        r#"import type {
  ActionContext,
  ActionResult,
  InspectContext,
  InspectResult,
  RequestContext,
  RequestResult,
  ResponseContext,
  ResponseResult,
} from "zniff/script";
import { $, Badge, Section } from "zniff/script";

export const meta = { match: "*.vicanso.dev", timeoutMs: 500 };

function checkDollarLockdown() {
  const same = $ === zniff && $.flows === zniff.flows && $.codec === zniff.codec && $.crypto === zniff.crypto;
  const frozen = Object.isFrozen($) && Object.isFrozen($.flows) && Object.isFrozen($.codec) && Object.isFrozen($.crypto);
  let globalBlocked = false;
  let propBlocked = false;
  const g: any = globalThis;
  try { g.$ = 1; } catch { globalBlocked = true; }
  const m: any = $;
  try { m.codec = null; } catch { propBlocked = true; }
  const innerShadow = () => {
    const $ = "shadow";
    return $ === "shadow" && zniff.codec.hexEncode("a") === "61";
  };
  return { same, frozen, blocked: globalBlocked && propBlocked, shadowOk: innerShadow() && $.codec.hexEncode("a") === "61" };
}

export function onRequest(ctx: RequestContext): RequestResult {
  const st = checkDollarLockdown();
  const sig = $.crypto.hmacSha256Hex(ctx.vars.secret, ctx.body);
  return { setHeaders: { "X-Dollar-Same": String(st.same && st.frozen && st.blocked && st.shadowOk), "X-Dollar-Sig": sig } };
}

export function onResponse(ctx: ResponseContext): ResponseResult {
  return { setHeaders: { "X-Dollar-Res": `${$ === zniff}:${$.crypto.sha256Hex(ctx.body).slice(0, 8)}` } };
}

export function inspect(ctx: InspectContext): InspectResult {
  return {
    overview: {
      view: (
        <Section title="Dollar SDK">
          <Badge tone={$ === zniff ? "ok" : "danger"}>{`${$ === zniff}:${$.codec.base64Encode(ctx.res.body)}`}</Badge>
        </Section>
      ),
    },
  };
}

export function onAction(ctx: ActionContext): ActionResult {
  const ids = $.flows.ids(ctx.filter);
  return { summary: `action:${$ === zniff}:${ids.length}:${$.flows.requestHeader(ids[0], "x-origin")}` };
}
"#,
    );

    let cfg = vec![ScriptConfig {
        id: "dollar-alias".into(),
        enabled: true,
        vars: BTreeMap::from([("secret".into(), "s3cr3t".into())]),
    }];
    let req_hdrs = run_req(
        &dir,
        &hub,
        &cfg,
        "@dollar-alias",
        vec![],
        b"payload".to_vec(),
    )
    .await;
    assert_eq!(hdr(&req_hdrs, "x-dollar-same"), Some("true"));
    assert_eq!(hdr(&req_hdrs, "x-dollar-sig").map(str::len), Some(64));

    let resolved = resolve_script_by_id(&dir.0, &cfg, "@dollar-alias").unwrap();
    let res_out = eval_response_script_async(
        hub.hook_session_host(),
        resolved.clone(),
        ScriptResponseInput {
            flow_id,
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/items".into(),
            url: "https://api.vicanso.dev/v1/items".into(),
            status: 200,
            headers: vec![],
            body: b"pong".to_vec(),
        },
    )
    .await
    .expect("onResponse with $ succeeds");
    assert!(
        hdr(&res_out.headers.unwrap(), "x-dollar-res")
            .unwrap()
            .starts_with("true:")
    );

    let inspected = eval_inspect_script_async(
        hub.hook_session_host(),
        resolved,
        Arc::new(ScriptInspectInput {
            flow_id,
            protocol: "HTTP/1.1".into(),
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/items".into(),
            url: "https://api.vicanso.dev/v1/items".into(),
            status: Some(200),
            error: None,
            elapsed_ms: Some(4),
            req_headers: vec![],
            req_body: vec![],
            res_body: b"abc".to_vec(),
            res_headers: vec![],
        }),
    )
    .await
    .expect("inspect with $ succeeds");
    let PreviewCardNode::Section { children, .. } = &inspected.overview[0] else {
        panic!("expected Section");
    };
    assert!(matches!(
        &children[0],
        PreviewCardNode::Badge { tone: PreviewTone::Ok, text, .. } if text == "true:YWJj"
    ));

    let report = eval_action_script_async(
        &dir.0,
        &cfg,
        hub.hook_session_host(),
        "@dollar-alias",
        "host:api.vicanso.dev",
        None,
    )
    .await
    .expect("onAction with $ succeeds");
    assert_eq!(report.summary, "action:true:1:sdk-test");

    // Re-running onRequest confirms inner `$` shadowing never leaked.
    let again = run_req(
        &dir,
        &hub,
        &cfg,
        "@dollar-alias",
        vec![],
        b"payload".to_vec(),
    )
    .await;
    assert_eq!(hdr(&again, "x-dollar-same"), Some("true"));
}

const JOSE_INSPECT_SCRIPT: &str = r#"
import type { InspectContext, InspectResult } from "zniff/script";
import { Badge, Callout, Code, KeyValue, Row, Section } from "zniff/script";

export const meta = { name: "JOSE Decrypt", match: "*.vicanso.dev", timeoutMs: 500 };

const CONFIG_PATH = "/v1/crypto/configs";
const CONFIG_QUERY = "supportCrypto=true";

function concatBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}

function findLatestCryptoConfig(): { flowId: number; key: string; joseKey?: string } | null {
  for (const id of zniff.flows.ids(`${CONFIG_PATH} 200`, 50)) {
    const url = zniff.flows.url(id) || "";
    if (!url.includes(CONFIG_PATH) || !url.includes(CONFIG_QUERY)) continue;
    const raw = zniff.flows.responseText(id);
    if (!raw) continue;
    try {
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed.key === "string") {
        return { flowId: id, key: parsed.key, joseKey: parsed.joseKey };
      }
    } catch {}
  }
  return null;
}

export function inspect(ctx: InspectContext): InspectResult | void {
  if ((ctx.res.header("x-content-encrypted") ?? "").trim().toLowerCase() !== "true") return;
  const found = findLatestCryptoConfig();
  if (!found) {
    return { response: { view: <Callout tone="warn" title="Missing key">none</Callout> } };
  }
  const jwe = ctx.res.json<Record<string, string>>();
  if (!jwe || !jwe.protected || !jwe.iv || !jwe.ciphertext || !jwe.tag) return;
  const header = JSON.parse(zniff.codec.utf8Decode(zniff.codec.base64UrlDecode(jwe.protected)));
  const cek = zniff.codec.base64Decode(found.key);
  const plainBytes = zniff.crypto.aes256GcmDecrypt(
    cek,
    zniff.codec.base64UrlDecode(jwe.iv),
    concatBytes(zniff.codec.base64UrlDecode(jwe.ciphertext), zniff.codec.base64UrlDecode(jwe.tag)),
    jwe.protected,
  );
  const formatted = JSON.stringify(JSON.parse(zniff.codec.utf8Decode(plainBytes)), null, 2);
  return {
    response: {
      view: (
        <Section title="JOSE 解密明文">
          <Row gap={6} wrap>
            <Badge tone="ok">{String(header.enc || "A256GCM")}</Badge>
            <Badge tone="accent">{String(header.alg || "dir")}</Badge>
          </Row>
          <KeyValue label="密钥来源" value={`Flow #${found.flowId}`} selectFlowId={found.flowId} />
          <Code language="json" copyValue={formatted}>{formatted}</Code>
        </Section>
      ),
    },
  };
}
"#;

#[tokio::test]
async fn jose_flattened_jwe_json_inspect_decrypts_without_mutating_body() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("jose-jwe-json");
    let hub = dir.hub();
    dir.write("jose-decrypt.tsx", JOSE_INSPECT_SCRIPT);

    let key_b64 = "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=";
    let raw_key = crate::session::base64_decode(key_b64).expect("32-byte base64 key");
    let cfg_id = hub.open(FlowDraft {
        protocol: Protocol::Http11,
        method: "GET".into(),
        host: "api.vicanso.dev".into(),
        path: "/v1/crypto/configs?supportCrypto=true".into(),
        url: "https://api.vicanso.dev/v1/crypto/configs?supportCrypto=true".into(),
        request_headers: vec![],
    });
    hub.set_response_for_test(
        cfg_id,
        200,
        vec![("Content-Type".into(), "application/json".into())],
    );
    let cfg_json = serde_json::json!({
        "key": key_b64,
        "joseKey": "00000000-0000-4000-8000-000000000001",
    });
    hub.append_body_bytes_for_test(
        cfg_id,
        Direction::Response,
        serde_json::to_vec(&cfg_json).unwrap().as_slice(),
    );
    hub.mark_finished(cfg_id);

    let protected_b64 = b64u(br#"{"alg":"dir","enc":"A256GCM"}"#);
    let nonce = b"123456789012";
    let plain = br#"{"userId":"u-889","nickname":"vicanso"}"#;
    let mut sealed = aes_gcm_encrypt(
        &ring::aead::AES_256_GCM,
        &raw_key,
        nonce,
        plain,
        protected_b64.as_bytes(),
    )
    .unwrap();
    let tag = sealed.split_off(sealed.len() - 16);
    let wire_body = serde_json::to_vec(&serde_json::json!({
        "protected": protected_b64,
        "iv": b64u(nonce),
        "ciphertext": b64u(&sealed),
        "tag": b64u(&tag),
    }))
    .unwrap();

    let resolved = resolve_script_by_id(&dir.0, &[], "@jose-decrypt").unwrap();
    let inspected = eval_inspect_script_async(
        hub.hook_session_host(),
        resolved,
        Arc::new(ScriptInspectInput {
            flow_id: 99,
            protocol: "HTTP/1.1".into(),
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/profile/me".into(),
            url: "https://api.vicanso.dev/v1/profile/me".into(),
            status: Some(200),
            error: None,
            elapsed_ms: Some(8),
            req_headers: vec![],
            req_body: vec![],
            res_headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Content-Encrypted".into(), "true".into()),
            ],
            res_body: wire_body,
        }),
    )
    .await
    .expect("JOSE inspect succeeds");

    let PreviewCardNode::Section {
        title, children, ..
    } = &inspected.response[0]
    else {
        panic!("expected Section card, got {:?}", inspected.response);
    };
    assert_eq!(title, "JOSE 解密明文");
    assert!(children.iter().any(|node| matches!(
        node,
        PreviewCardNode::Code { language, code, .. }
            if language.as_deref() == Some("json") && code.contains("\"u-889\"")
    )));
}

#[tokio::test]
async fn live_interceptor_quota_circuits_and_rich_view_components() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempSdkDir::new("quota-views");
    let hub = dir.hub();

    for i in 0..20 {
        let id = hub.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: format!("/v1/item/{i}"),
            url: format!("https://api.vicanso.dev/v1/item/{i}"),
            request_headers: vec![],
        });
        hub.set_response_for_test(id, 200, vec![]);
        hub.append_body_bytes_for_test(id, Direction::Response, b"res");
        hub.mark_finished(id);
    }

    dir.write(
        "quota.tsx",
        r#"
export const meta = { match: "*.vicanso.dev", timeoutMs: 200 };
export function onRequest() {
  for (const id of zniff.flows.ids("host:api.vicanso.dev")) {
    zniff.flows.responseBody(id);
  }
}
"#,
    );
    let resolved_quota = resolve_script_by_id(&dir.0, &[], "@quota").unwrap();
    let err = eval_request_script_async(
        hub.hook_session_host(),
        resolved_quota,
        ScriptRequestInput {
            flow_id: 99,
            method: "GET".into(),
            scheme: "https".into(),
            host: "api.vicanso.dev".into(),
            url: "https://api.vicanso.dev/v1/next".into(),
            path: "/v1/next".into(),
            headers: vec![],
            body: vec![],
        },
    )
    .await
    .expect_err("17th body read in live onRequest must hit quota");
    assert!(err.contains("quota exceeded"), "{err}");

    // 3 consecutive timeouts trip the live Interceptor circuit breaker.
    dir.write(
        "spin.tsx",
        r#"
export const meta = { match: "*.vicanso.dev", timeoutMs: 15 };
export function onRequest() { while (true) {} }
"#,
    );
    let resolved_spin = resolve_script_by_id(&dir.0, &[], "@spin").unwrap();
    crate::script_worker::reset_script_circuit(&resolved_spin.circuit_key);
    for expected in ["timed out", "timed out", "circuit breaker tripped"] {
        let spin_err = eval_request_script_async(
            hub.hook_session_host(),
            resolved_spin.clone(),
            ScriptRequestInput {
                flow_id: 100,
                method: "GET".into(),
                scheme: "https".into(),
                host: "api.vicanso.dev".into(),
                url: "https://api.vicanso.dev/v1/spin".into(),
                path: "/v1/spin".into(),
                headers: vec![],
                body: vec![],
            },
        )
        .await
        .expect_err("timeout/breaker error expected");
        assert!(spin_err.contains(expected), "{spin_err}");
    }
    assert!(crate::script_worker::is_circuit_tripped(
        &resolved_spin.circuit_key
    ));
    crate::script_worker::reset_script_circuit(&resolved_spin.circuit_key);

    // Rich TSX layout primitives (Tabs, Collapsible, Table, Row, Col, View, Text, Divider).
    dir.write(
        "rich-views.tsx",
        r#"
import { Row, Text, Badge, Collapsible, KeyValue, Tabs, Tab, Table, Col, View, Divider } from "zniff/script";
export const meta = { match: "*.vicanso.dev", timeoutMs: 300 };
export function inspect(ctx) {
  return {
    overview: {
      view: (
        <Row gap={8} wrap justify="between">
          <Text tone="accent" bold size="base">Overview</Text>
          <Badge tone="ok" selectFlowId={ctx.id}>SELF</Badge>
          <Divider />
        </Row>
      ),
    },
    request: {
      view: (
        <Collapsible title="ReqTree" defaultOpen={false}>
          <KeyValue label="Q" value={String(ctx.query.length)} />
        </Collapsible>
      ),
    },
    response: {
      view: (
        <Tabs>
          <Tab label="Metrics"><Table columns={["ColA", "ColB"]} rows={[["k", "v"]]} /></Tab>
          <Tab label="Raw"><Col gap={4}><View bordered padding={4}><Text mono size="xs">cell</Text></View></Col></Tab>
        </Tabs>
      ),
    },
  };
}
"#,
    );
    let rich_resolved = resolve_script_by_id(&dir.0, &[], "@rich-views").unwrap();
    let rich = eval_inspect_script_async(
        hub.hook_session_host(),
        rich_resolved,
        Arc::new(ScriptInspectInput {
            flow_id: 4,
            protocol: "HTTP/1.1".into(),
            method: "POST".into(),
            host: "api.vicanso.dev".into(),
            path: "/v1/preview?x=9".into(),
            url: "https://api.vicanso.dev/v1/preview?x=9".into(),
            status: Some(200),
            error: None,
            elapsed_ms: Some(3),
            req_headers: vec![],
            req_body: vec![],
            res_headers: vec![],
            res_body: vec![],
        }),
    )
    .await
    .expect("rich view inspect succeeds");
    assert!(matches!(
        &rich.overview[0],
        PreviewCardNode::Row { children, .. }
            if matches!(&children[0], PreviewCardNode::Text { size: Some(TextSizeTier::Base), bold: true, .. })
    ));
    assert!(matches!(
        &rich.request[0],
        PreviewCardNode::Collapsible { title, default_open: false, .. } if title == "ReqTree"
    ));
    assert!(matches!(
        &rich.response[0],
        PreviewCardNode::Tabs { items }
            if items.len() == 2 && items[0].label == "Metrics" && items[1].label == "Raw"
    ));
    assert!(scripts_dir(&dir.0).join("rich-views.tsx").is_file());
}
