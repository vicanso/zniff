//! Native filesystem storage, initialization status inspection, and QuickJS
//! compile/export validation for `<data_dir>/hooks/*.tsx` script hooks.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::hook_runtime::{ensure_hook_types, hook_circuit_key, hooks_dir, list_script_hooks};
use crate::hook_spec::{
    HookInitStatus, HookStage, HookValidationResult, ScriptHookConfig, ScriptHookEntry,
    ZNIFF_HOOK_DTS, sanitize_hook_script_file, transpile_hook_tsx,
};
use crate::layout_tsx::MAX_LAYOUT_SCRIPT_BYTES;
use crate::script_worker::{
    PACKET_MEM_LIMIT_BYTES, WarmLayoutVm, format_js_err, note_warm_eval, reset_script_circuit,
    run_vm_task_blocking,
};

const VALIDATION_TIMEOUT_MS: u64 = 200;

/// Inspects `<data_dir>/hooks` directory and `zniff-hook.d.ts` freshness.
pub fn inspect_hook_init_status(data_dir: &Path) -> HookInitStatus {
    let dir = hooks_dir(data_dir);
    let dir_exists = dir.is_dir();
    let dts_path = dir.join("zniff-hook.d.ts");
    let dts_exists = dts_path.is_file();
    let dts_up_to_date = dts_exists
        && fs::read_to_string(&dts_path)
            .map(|text| text == ZNIFF_HOOK_DTS)
            .unwrap_or(false);
    let script_count = if dir_exists {
        list_script_hooks(data_dir, &[]).len()
    } else {
        0
    };
    HookInitStatus {
        dir_path: dir.display().to_string(),
        dir_exists,
        dts_exists,
        dts_up_to_date,
        script_count,
    }
}

/// Lists merged `[[script_hooks]]` and disk scripts with source code and circuit state.
pub fn list_script_hook_entries(
    data_dir: &Path,
    configured: &[ScriptHookConfig],
) -> Vec<ScriptHookEntry> {
    let dir = hooks_dir(data_dir);
    let var_map: BTreeMap<String, BTreeMap<String, String>> = configured
        .iter()
        .map(|cfg| (cfg.id.to_ascii_lowercase(), cfg.vars.clone()))
        .collect();
    list_script_hooks(data_dir, configured)
        .into_iter()
        .map(|item| {
            let source = if item.has_file {
                read_bounded_hook_source(&dir.join(&item.file_name))
            } else {
                String::new()
            };
            let vars = var_map
                .get(&item.id.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default();
            ScriptHookEntry {
                id: item.id,
                name: item.name,
                file_name: item.file_name,
                configured: item.configured,
                has_file: item.has_file,
                stages: item.stages,
                timeout_ms: item.timeout_ms,
                vars,
                circuit_tripped: item.circuit_tripped,
                source,
            }
        })
        .collect()
}

fn read_bounded_hook_source(path: &Path) -> String {
    let Ok(meta) = fs::metadata(path) else {
        return String::new();
    };
    if meta.len() > MAX_LAYOUT_SCRIPT_BYTES as u64 {
        return String::new();
    }
    fs::read_to_string(path).unwrap_or_default()
}

/// Writes `<data_dir>/hooks/<file_name>`, syncing `zniff-hook.d.ts` and clearing its circuit.
pub fn save_script_hook_file(
    data_dir: &Path,
    file_name: &str,
    source: &str,
) -> Result<String, String> {
    if source.len() > MAX_LAYOUT_SCRIPT_BYTES {
        return Err(format!(
            "hook script exceeds size limit ({MAX_LAYOUT_SCRIPT_BYTES} bytes)"
        ));
    }
    let clean_file = sanitize_hook_script_file(file_name)?;
    ensure_hook_types(data_dir)
        .map_err(|err| format!("failed to prepare hooks directory: {err}"))?;
    let path = hooks_dir(data_dir).join(&clean_file);
    fs::write(&path, source).map_err(|err| format!("failed to write `{clean_file}`: {err}"))?;
    reset_script_circuit(&hook_circuit_key(&path));
    Ok(clean_file)
}

/// Deletes `<data_dir>/hooks/<file_name>` if present and resets its circuit breaker.
pub fn delete_script_hook_file(data_dir: &Path, file_name: &str) -> Result<(), String> {
    let clean_file = sanitize_hook_script_file(file_name)?;
    let path = hooks_dir(data_dir).join(&clean_file);
    if path.exists() {
        fs::remove_file(&path).map_err(|err| format!("failed to delete `{clean_file}`: {err}"))?;
    }
    reset_script_circuit(&hook_circuit_key(&path));
    Ok(())
}

/// Resets the timeout circuit breaker for `<data_dir>/hooks/<file_name>`.
pub fn reset_hook_circuit_for_file(data_dir: &Path, file_name: &str) -> Result<(), String> {
    let clean_file = sanitize_hook_script_file(file_name)?;
    let path = hooks_dir(data_dir).join(clean_file);
    reset_script_circuit(&hook_circuit_key(&path));
    Ok(())
}

/// Transpiles a TSX hook script and checks syntax plus exported lifecycle stages in QuickJS.
pub fn validate_script_hook_source(source: &str) -> HookValidationResult {
    let transpiled = match transpile_hook_tsx(source) {
        Ok(js) => js,
        Err(err) => {
            return HookValidationResult {
                ok: false,
                exported_stages: Vec::new(),
                error: Some(err),
            };
        }
    };

    let eval_res = run_vm_task_blocking(VALIDATION_TIMEOUT_MS, move |vm_slot, _| {
        eval_exported_stages(vm_slot, &transpiled)
    });

    match eval_res {
        Ok(stages) => HookValidationResult {
            ok: true,
            exported_stages: stages,
            error: None,
        },
        Err(err) => HookValidationResult {
            ok: false,
            exported_stages: Vec::new(),
            error: Some(err),
        },
    }
}

fn eval_exported_stages(
    vm_slot: &mut Option<WarmLayoutVm>,
    transpiled: &str,
) -> Result<Vec<HookStage>, String> {
    if vm_slot.is_none() {
        *vm_slot = Some(WarmLayoutVm::new()?);
    } else {
        note_warm_eval();
    }
    let vm = vm_slot
        .as_ref()
        .ok_or_else(|| "script VM unavailable".to_string())?;

    let probe = format!(
        "(() => {{\n\
         \"use strict\";\n\
         globalThis.__zniff_hook_default = undefined;\n\
         globalThis.__zniff_hook_exports = undefined;\n\
         try {{\n\
           {transpiled}\n\
           const __exp = globalThis.__zniff_hook_exports;\n\
           const __def = globalThis.__zniff_hook_default;\n\
           const __has = (name, fnVal) => Boolean(\n\
             (__exp && typeof __exp[name] === \"function\") ||\n\
             typeof fnVal === \"function\" ||\n\
             (__def && typeof __def === \"object\" && typeof __def[name] === \"function\") ||\n\
             (typeof __def === \"function\" && (!__def.name || __def.name === name))\n\
           );\n\
           const __stages = [];\n\
           if (__has(\"onRequest\", typeof onRequest === \"function\" ? onRequest : undefined)) __stages.push(\"request\");\n\
           if (__has(\"onResponse\", typeof onResponse === \"function\" ? onResponse : undefined)) __stages.push(\"response\");\n\
           if (__has(\"onPreview\", typeof onPreview === \"function\" ? onPreview : undefined)) __stages.push(\"preview\");\n\
           if (__has(\"onRun\", typeof onRun === \"function\" ? onRun : undefined)) __stages.push(\"run\");\n\
           return JSON.stringify(__stages);\n\
         }} finally {{\n\
           globalThis.__zniff_hook_default = undefined;\n\
           globalThis.__zniff_hook_exports = undefined;\n\
         }}\n\
         }})()"
    );

    let (res, timed_out) = vm.with_budget(PACKET_MEM_LIMIT_BYTES, VALIDATION_TIMEOUT_MS, |cx| {
        cx.with(|cx| {
            cx.eval::<String, _>(probe.as_str())
                .map_err(|err| format_js_err(&cx, err))
        })
    });
    if timed_out || !vm.maintain_memory() {
        *vm_slot = None;
    }
    let json = res?;
    serde_json::from_str::<Vec<HookStage>>(&json)
        .map_err(|err| format!("invalid validation stage list: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook_spec::default_script_hook_template;
    use std::time::UNIX_EPOCH;

    struct TempHooksDir {
        path: std::path::PathBuf,
    }

    impl TempHooksDir {
        fn new(tag: &str) -> Self {
            let nanos = crate::clock::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "zniff-hook-store-{tag}-{}-{nanos}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempHooksDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn init_status_tracks_missing_outdated_and_synced_states() {
        let dir = TempHooksDir::new("status");
        let initial = inspect_hook_init_status(&dir.path);
        assert!(!initial.dir_exists);
        assert!(!initial.dts_exists);
        assert!(!initial.is_initialized());
        assert!(!initial.needs_dts_sync());

        let hooks_path = hooks_dir(&dir.path);
        fs::create_dir_all(&hooks_path).unwrap();
        fs::write(hooks_path.join("zniff-hook.d.ts"), "// outdated").unwrap();
        let outdated = inspect_hook_init_status(&dir.path);
        assert!(outdated.dir_exists);
        assert!(outdated.dts_exists);
        assert!(!outdated.dts_up_to_date);
        assert!(!outdated.is_initialized());
        assert!(outdated.needs_dts_sync());

        ensure_hook_types(&dir.path).unwrap();
        let ready = inspect_hook_init_status(&dir.path);
        assert!(ready.is_initialized());
        assert!(!ready.needs_dts_sync());
        assert_eq!(ready.script_count, 0);
    }

    #[test]
    fn save_list_validate_and_delete_hook_entries_roundtrip() {
        let dir = TempHooksDir::new("crud");
        let starter = default_script_hook_template("orders");
        let valid = validate_script_hook_source(&starter);
        assert!(valid.ok, "{:?}", valid.error);
        assert_eq!(
            valid.exported_stages,
            vec![HookStage::Request, HookStage::Preview]
        );

        let invalid = validate_script_hook_source("export function onRequest( { broken");
        assert!(!invalid.ok);
        assert!(invalid.error.is_some());

        let saved_name = save_script_hook_file(&dir.path, "orders.tsx", &starter).unwrap();
        assert_eq!(saved_name, "orders.tsx");

        let cfg = ScriptHookConfig {
            id: "orders".into(),
            name: "Orders".into(),
            script: saved_name.clone(),
            stages: vec![HookStage::Request, HookStage::Preview],
            timeout_ms: 80,
            vars: BTreeMap::from([("env".into(), "qa".into())]),
        };
        let entries = list_script_hook_entries(&dir.path, &[cfg]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].source, starter);
        assert_eq!(entries[0].vars.get("env").map(String::as_str), Some("qa"));
        assert_eq!(inspect_hook_init_status(&dir.path).script_count, 1);

        let key = hook_circuit_key(&hooks_dir(&dir.path).join("orders.tsx"));
        for _ in 0..3 {
            crate::script_worker::record_hook_eval_outcome(&key, true);
        }
        assert!(crate::script_worker::is_circuit_tripped(&key));
        reset_hook_circuit_for_file(&dir.path, "orders.tsx").unwrap();
        assert!(!crate::script_worker::is_circuit_tripped(&key));

        delete_script_hook_file(&dir.path, "orders.tsx").unwrap();
        assert!(list_script_hook_entries(&dir.path, &[]).is_empty());
    }

    #[test]
    fn validates_full_jose_decrypt_hook_inline_and_interface_variants() {
        const HEADER: &str = concat!(
            "import type { HeaderPair, PreviewHookContext } from \"zniff/hook\";\n",
            "import { Badge, Callout, Code, KeyValue, Row, Section } from \"zniff/hook\";\n",
        );
        const TEMPLATE: &str = r#"
const CONFIG_PATH = "/v1/crypto/configs";
const CONFIG_QUERY = "supportCrypto=true";
const MAX_CODE_BYTES = 52 * 1024;
const MAX_COPY_BYTES = 15 * 1024;

interface JweParts {
  protectedB64: string;
  encryptedKeyB64: string;
  ivB64: string;
  ciphertextB64: string;
  tagB64: string;
  extraAadB64?: string;
}

interface CryptoConfig {
  key: string;
  joseKey?: string;
  isCurrentKeyValid?: boolean;
  expiredAt?: string;
  algorithms?: string;
}
__EXTRA_IFACES__
function getHeader(headers: HeaderPair[], name: string): string | null {
  const target = name.toLowerCase();
  for (const [k, v] of headers) {
    if (k.toLowerCase() === target) return v;
  }
  return null;
}

function concatBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}

function truncateUtf8(text: string, maxBytes: number): __TRUNCATE_RET__ {
  if (zniff.codec.utf8Encode(text).length <= maxBytes) {
    return { text, truncated: false };
  }
  let end = Math.min(text.length, maxBytes);
  while (end > 0 && zniff.codec.utf8Encode(text.slice(0, end)).length > maxBytes) {
    end = Math.floor(end * 0.9);
  }
  return {
    text: text.slice(0, end) + "\n... (内容超过视图上限，已截断)",
    truncated: true,
  };
}

function findLatestCryptoConfig(): __FIND_RET__ {
  const ids = zniff.flows.ids(`${CONFIG_PATH} 200`, 50);
  for (const id of ids) {
    const url = zniff.flows.url(id) || "";
    if (url.indexOf(CONFIG_PATH) < 0 || url.indexOf(CONFIG_QUERY) < 0) continue;
    const rawText = zniff.flows.responseText(id);
    if (!rawText) continue;
    try {
      const parsed = JSON.parse(rawText);
      const cfg: CryptoConfig | null =
        parsed && typeof parsed.key === "string"
          ? parsed
          : parsed && parsed.data && typeof parsed.data.key === "string"
            ? parsed.data
            : null;
      if (cfg && cfg.key) {
        return { flowId: id, cfg };
      }
    } catch {
    }
  }
  return null;
}

function toCompactParts(token: string): JweParts | null {
  const parts = token.trim().split(".");
  if (parts.length !== 5) return null;
  return {
    protectedB64: parts[0],
    encryptedKeyB64: parts[1],
    ivB64: parts[2],
    ciphertextB64: parts[3],
    tagB64: parts[4],
  };
}

function objectToJweParts(obj: Record<string, unknown>): JweParts | null {
  if (
    typeof obj.protected === "string" &&
    typeof obj.iv === "string" &&
    typeof obj.ciphertext === "string" &&
    typeof obj.tag === "string"
  ) {
    return {
      protectedB64: obj.protected,
      encryptedKeyB64: typeof obj.encrypted_key === "string" ? obj.encrypted_key : "",
      ivB64: obj.iv,
      ciphertextB64: obj.ciphertext,
      tagB64: obj.tag,
      extraAadB64: typeof obj.aad === "string" ? obj.aad : undefined,
    };
  }
  return null;
}

function extractJweParts(raw: string): JweParts | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const compact = toCompactParts(trimmed);
  if (compact) return compact;
  try {
    const parsed = JSON.parse(trimmed);
    if (typeof parsed === "string") return toCompactParts(parsed);
    if (parsed && typeof parsed === "object") {
      const direct = objectToJweParts(parsed as Record<string, unknown>);
      if (direct) return direct;
      for (const field of ["data", "jwe", "payload"]) {
        const inner = (parsed as Record<string, unknown>)[field];
        if (typeof inner === "string") {
          const hit = toCompactParts(inner);
          if (hit) return hit;
        } else if (inner && typeof inner === "object") {
          const hit = objectToJweParts(inner as Record<string, unknown>);
          if (hit) return hit;
        }
      }
    }
  } catch {
  }
  return null;
}

function decryptJwe(parts: JweParts, cfg: CryptoConfig) {
  const headerText = zniff.codec.utf8Decode(zniff.codec.base64UrlDecode(parts.protectedB64));
  const header = JSON.parse(headerText);
  const masterKey = zniff.codec.base64Decode(cfg.key);
  const alg = String(header.alg || "dir");
  const enc = String(header.enc || cfg.algorithms || "A256GCM");

  let cek: Uint8Array;
  if (alg === "dir" || !parts.encryptedKeyB64) {
    cek = masterKey;
  } else if (alg === "A256GCMKW" && header.iv && header.tag) {
    const kwIv = zniff.codec.base64UrlDecode(String(header.iv));
    const kwCt = zniff.codec.base64UrlDecode(parts.encryptedKeyB64);
    const kwTag = zniff.codec.base64UrlDecode(String(header.tag));
    cek = zniff.crypto.aes256GcmDecrypt(masterKey, kwIv, concatBytes(kwCt, kwTag));
  } else {
    throw new Error(`暂不支持的 JWE alg: ${alg}`);
  }

  const iv = zniff.codec.base64UrlDecode(parts.ivB64);
  const ciphertext = zniff.codec.base64UrlDecode(parts.ciphertextB64);
  const tag = zniff.codec.base64UrlDecode(parts.tagB64);
  const aad = parts.extraAadB64
    ? `${parts.protectedB64}.${parts.extraAadB64}`
    : parts.protectedB64;
  const ctWithTag = concatBytes(ciphertext, tag);
  let plainBytes: Uint8Array;
  if (enc === "A256GCM") {
    plainBytes = zniff.crypto.aes256GcmDecrypt(cek, iv, ctWithTag, aad);
  } else if (enc === "A128GCM") {
    plainBytes = zniff.crypto.aes128GcmDecrypt(cek, iv, ctWithTag, aad);
  } else {
    throw new Error(`暂不支持的 JWE enc: ${enc}`);
  }
  if (header.zip === "DEF") plainBytes = zniff.codec.inflate(plainBytes);
  return { header, alg, enc, plainText: zniff.codec.utf8Decode(plainBytes) };
}

export function onPreview(ctx: PreviewHookContext) {
  if (ctx.side !== "response") return;
  const encrypted = getHeader(ctx.res.headers, "x-content-encrypted");
  if (!encrypted || encrypted.trim().toLowerCase() !== "true") return;

  const found = findLatestCryptoConfig();
  if (!found) {
    return {
      res: {
        view: (
          <Section title="JOSE 解密">
            <Callout tone="warn" title="未找到密钥配置">
              当前会话中还没有成功的 {CONFIG_PATH}?{CONFIG_QUERY}（HTTP 200）响应，抓到该接口后再点击本条请求即可自动解密。
            </Callout>
          </Section>
        ),
      },
    };
  }

  const parts = extractJweParts(ctx.res.text());
  if (!parts) {
    return {
      res: {
        view: (
          <Section title="JOSE 解密">
            <Callout tone="warn" title="未识别到 JWE 密文">
              响应头带有 x-content-encrypted: true，但响应体既不是 JWE JSON（protected/iv/ciphertext/tag），也不是 5 段 Compact JWE。
            </Callout>
          </Section>
        ),
      },
    };
  }

  try {
    const { header, alg, enc, plainText } = decryptJwe(parts, found.cfg);
    let formatted = plainText;
    let language = "text";
    try {
      formatted = JSON.stringify(JSON.parse(plainText), null, 2);
      language = "json";
    } catch {
    }
    const { text: displayText, truncated } = truncateUtf8(formatted, MAX_CODE_BYTES);
    const canCopy = zniff.codec.utf8Encode(formatted).length <= MAX_COPY_BYTES;
    const kidMismatch =
      Boolean(header.kid && found.cfg.joseKey && String(header.kid) !== found.cfg.joseKey);

    return {
      res: {
        view: (
          <Section title="JOSE 解密明文">
            <Row gap={6} wrap>
              <Badge tone="ok">{enc}</Badge>
              <Badge tone="accent">{alg}</Badge>
              {truncated ? <Badge tone="warn">已截断</Badge> : null}
              {kidMismatch ? <Badge tone="warn">kid 与最新配置不一致</Badge> : null}
            </Row>
            <KeyValue label="密钥来源" value={`Flow #${found.flowId}`} selectFlowId={found.flowId} />
            {found.cfg.joseKey ? (
              <KeyValue label="joseKey" value={found.cfg.joseKey} copyValue={found.cfg.joseKey} />
            ) : null}
            {found.cfg.expiredAt ? <KeyValue label="expiredAt" value={found.cfg.expiredAt} /> : null}
            <Code language={language} copyValue={canCopy ? formatted : undefined}>{displayText}</Code>
          </Section>
        ),
      },
    };
  } catch (err) {
    return {
      res: {
        view: (
          <Section title="JOSE 解密失败">
            <Callout tone="danger" title="AES-GCM 解密出错">{String(err)}</Callout>
            <KeyValue label="当前使用密钥来源" value={`Flow #${found.flowId}`} selectFlowId={found.flowId} />
            {found.cfg.joseKey ? <KeyValue label="最新 joseKey" value={found.cfg.joseKey} /> : null}
          </Section>
        ),
      },
    };
  }
}
"#;
        const EXTRA_IFACES: &str = "\ninterface TruncateResult {\n  text: string;\n  truncated: boolean;\n}\n\ninterface CryptoConfigMatch {\n  flowId: number;\n  cfg: CryptoConfig;\n}\n";

        let cases = [
            (
                "inline",
                "",
                "{ text: string; truncated: boolean }",
                "{ flowId: number; cfg: CryptoConfig } | null",
            ),
            (
                "interface",
                EXTRA_IFACES,
                "TruncateResult",
                "CryptoConfigMatch | null",
            ),
        ];
        for (label, ifaces, trunc_ret, find_ret) in cases {
            let body = TEMPLATE
                .replace("__EXTRA_IFACES__", ifaces)
                .replace("__TRUNCATE_RET__", trunc_ret)
                .replace("__FIND_RET__", find_ret);
            let res = validate_script_hook_source(&format!("{HEADER}{body}"));
            assert!(res.ok, "{label} variant failed: {:?}", res.error);
            assert_eq!(res.exported_stages, vec![HookStage::Preview]);
        }
    }
}
