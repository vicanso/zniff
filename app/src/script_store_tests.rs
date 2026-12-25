use super::*;
use crate::script_spec::default_script_template;

struct TempScriptsDir {
    path: PathBuf,
}

impl TempScriptsDir {
    fn new(tag: &str) -> Self {
        let nanos = crate::clock::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "zniff-script-store-{tag}-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempScriptsDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn init_status_tracks_scripts_dir_dts_and_legacy_hooks_without_modifying_hooks() {
    let dir = TempScriptsDir::new("status");
    let initial = inspect_script_init_status(&dir.path);
    assert!(!initial.dir_exists);
    assert!(!initial.dts_exists);
    assert!(!initial.legacy_hooks_present);
    assert!(!initial.is_initialized());

    // Empty legacy hooks/ directory does not flag legacy_hooks_present.
    let hooks_path = legacy_hooks_dir(&dir.path);
    fs::create_dir_all(&hooks_path).unwrap();
    assert!(!inspect_script_init_status(&dir.path).legacy_hooks_present);

    // Non-empty hooks/ directory flags legacy_hooks_present and remains untouched.
    let legacy_file = hooks_path.join("old-hook.tsx");
    fs::write(&legacy_file, "export function onPreview() {}").unwrap();
    let with_legacy = inspect_script_init_status(&dir.path);
    assert!(with_legacy.legacy_hooks_present);
    assert!(!with_legacy.dir_exists);

    // Outdated zniff-script.d.ts -> needs_dts_sync.
    let scripts_path = scripts_dir(&dir.path);
    fs::create_dir_all(&scripts_path).unwrap();
    fs::write(scripts_path.join("zniff-script.d.ts"), "// outdated").unwrap();
    let outdated = inspect_script_init_status(&dir.path);
    assert!(outdated.dir_exists);
    assert!(outdated.dts_exists);
    assert!(!outdated.dts_up_to_date);
    assert!(outdated.needs_dts_sync());
    assert!(outdated.legacy_hooks_present);

    ensure_script_types(&dir.path).unwrap();
    let ready = inspect_script_init_status(&dir.path);
    assert!(ready.is_initialized());
    assert!(!ready.needs_dts_sync());
    assert_eq!(ready.script_count, 0);
    assert!(ready.legacy_hooks_present);
    assert_eq!(
        fs::read_to_string(&legacy_file).unwrap(),
        "export function onPreview() {}"
    );
}

#[test]
fn validate_script_extracts_meta_and_infers_roles_strictly_from_exports() {
    let starter = default_script_template("orders");
    let res = validate_script_source(&starter);
    assert!(res.ok, "{:?}", res.error);
    assert_eq!(res.meta.name.as_deref(), Some("orders"));
    assert_eq!(res.meta.match_patterns, vec!["*.vicanso.dev"]);
    assert_eq!(res.meta.timeout_ms, Some(80));
    assert_eq!(
        res.roles,
        vec![ScriptRole::Interceptor, ScriptRole::Inspector]
    );
    assert!(res.exports.on_request);
    assert!(!res.exports.on_response);
    assert!(res.exports.inspect);
    assert!(!res.exports.on_action);

    // Multi-pattern meta + all three roles + private unexported helper ignored.
    let multi = r#"
import type { ScriptMeta, RequestContext, ResponseContext, InspectContext, ActionContext } from "zniff/script";

const HOST_A = "api.vicanso.dev/v1";
const meta_shadow = { name: "Shadow" };
function onRequest() {}

export const meta: ScriptMeta = {
  name: "Vicanso Full",
  match: [HOST_A, "*.vicanso.dev/auth"],
  timeoutMs: 250,
};

export function onResponse(ctx: ResponseContext) {
  return { setHeaders: { "X-Tag": "ok" } };
}
export function inspect(ctx: InspectContext) {
  return {};
}
export function onAction(ctx: ActionContext) {
  return { summary: "done" };
}
"#;
    let parsed = validate_script_source(multi);
    assert!(parsed.ok, "{:?}", parsed.error);
    assert_eq!(parsed.meta.name.as_deref(), Some("Vicanso Full"));
    assert_eq!(
        parsed.meta.match_patterns,
        vec!["api.vicanso.dev/v1", "*.vicanso.dev/auth"]
    );
    assert_eq!(parsed.meta.timeout_ms, Some(250));
    assert_eq!(
        parsed.roles,
        vec![
            ScriptRole::Interceptor,
            ScriptRole::Inspector,
            ScriptRole::Action,
        ]
    );
    assert!(!parsed.exports.on_request);
    assert!(parsed.exports.on_response);

    // Unexported `meta` and unexported role functions are ignored.
    let unexported = r#"
const meta = { name: "Private", match: "api.vicanso.dev" };
function inspect() { return {}; }
export function onAction() { return { summary: "ok" }; }
"#;
    let unexp_res = validate_script_source(unexported);
    assert!(unexp_res.ok, "{:?}", unexp_res.error);
    assert_eq!(unexp_res.meta, ScriptMeta::default());
    assert_eq!(unexp_res.roles, vec![ScriptRole::Action]);
    assert!(unexp_res.warnings.is_empty());

    // Invalid meta shapes fail cleanly.
    assert!(!validate_script_source(r#"export const meta = { match: "/missing-host" };"#).ok);
    assert!(!validate_script_source(r#"export const meta = { timeoutMs: NaN };"#).ok);
    assert!(!validate_script_source(r#"export const onRequest = 123;"#).ok);
}

#[test]
fn save_list_and_delete_script_entries_preserve_enabled_and_vars() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempScriptsDir::new("crud");
    let src = r#"
import type { ScriptMeta, InspectContext } from "zniff/script";
export const meta: ScriptMeta = {
  name: "Vicanso Auth",
  match: "api.vicanso.dev/auth",
  timeoutMs: 150,
};
export function inspect(ctx: InspectContext) {
  return {};
}
"#;
    let saved = save_script_file(&dir.path, "auth.tsx", src).unwrap();
    assert_eq!(saved, "auth.tsx");
    assert!(scripts_dir(&dir.path).join("zniff-script.d.ts").is_file());

    let cfg = ScriptConfig {
        id: "auth".into(),
        enabled: false,
        vars: BTreeMap::from([("env".into(), "staging".into())]),
    };
    let entries = list_script_entries(&dir.path, std::slice::from_ref(&cfg));
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].enabled);
    assert_eq!(entries[0].meta.name.as_deref(), Some("Vicanso Auth"));
    assert_eq!(entries[0].meta.match_patterns, vec!["api.vicanso.dev/auth"]);
    assert_eq!(entries[0].roles, vec![ScriptRole::Inspector]);
    assert_eq!(
        entries[0].vars.get("env").map(String::as_str),
        Some("staging")
    );

    let summaries = list_script_summaries(&dir.path, std::slice::from_ref(&cfg));
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].id, "auth");
    assert!(!summaries[0].enabled);
    assert_eq!(summaries[0].roles, vec![ScriptRole::Inspector]);

    let ca = std::sync::Arc::new(crate::ca::Ca::open(&dir.path).unwrap());
    let hub = crate::proxy::new_desktop_hub(ca).unwrap();
    hub.set_scripts(std::slice::from_ref(&cfg));
    assert_eq!(hub.scripts(), vec![cfg]);

    let key = script_circuit_key(&scripts_dir(&dir.path).join("auth.tsx"));
    for _ in 0..3 {
        crate::script_worker::record_hook_eval_outcome(&key, true);
    }
    assert!(crate::script_worker::is_circuit_tripped(&key));
    reset_script_circuit_for_file(&dir.path, "auth.tsx").unwrap();
    assert!(!crate::script_worker::is_circuit_tripped(&key));

    delete_script_file(&dir.path, "auth.tsx").unwrap();
    assert!(list_script_entries(&dir.path, &[]).is_empty());
}

#[test]
fn quickjs_enrich_ctx_provides_case_insensitive_header_lookup() {
    let rt = rquickjs::Runtime::new().unwrap();
    let cx = rquickjs::Context::full(&rt).unwrap();
    cx.with(|cx| {
        crate::hook_bridge::install_zniff_globals(&cx).unwrap();
        cx.eval::<(), _>(crate::script_worker::SANDBOX_PRELUDE)
            .unwrap();
        cx.eval::<(), _>(crate::hook_view_spec::HOOK_VIEW_JS_PRELUDE)
            .unwrap();
        let out: String = cx
            .eval(
                r#"(() => {
                    const ctx = {
                      req: { headers: [["X-Request-Id", "abc-123"]], body: new Uint8Array(0) },
                      res: { headers: [["Content-Type", "application/json"]], body: new Uint8Array(0) },
                    };
                    __zniff_enrich_ctx(ctx);
                    return JSON.stringify([
                      ctx.req.header("x-request-id"),
                      ctx.res.header("CONTENT-TYPE"),
                      ctx.res.header("missing"),
                    ]);
                })()"#,
            )
            .unwrap();
        assert_eq!(out, r#"["abc-123","application/json",null]"#);
    });
}

#[test]
fn matching_scripts_respects_enabled_and_roles_without_waking_vm_on_empty() {
    let _gate = crate::script_worker::test_gate::write_permit();
    let dir = TempScriptsDir::new("matching");
    let init_before = crate::script_worker::vm_init_count();
    assert!(
        matching_scripts(
            &dir.path,
            &[],
            ScriptRole::Interceptor,
            "api.vicanso.dev",
            "/v1/orders"
        )
        .is_empty()
    );
    assert!(!has_matching_interceptors(
        &dir.path,
        &[],
        "api.vicanso.dev",
        "/v1/orders",
        false
    ));
    assert_eq!(crate::script_worker::vm_init_count(), init_before);

    save_script_file(&dir.path, "orders.tsx", &default_script_template("orders")).unwrap();
    let enabled_cfg = vec![ScriptConfig {
        id: "orders".into(),
        enabled: true,
        vars: BTreeMap::from([("env".into(), "staging".into())]),
    }];
    let req_hits = matching_scripts(
        &dir.path,
        &enabled_cfg,
        ScriptRole::Interceptor,
        "api.vicanso.dev",
        "/v1/orders",
    );
    assert_eq!(req_hits.len(), 1);
    assert_eq!(
        req_hits[0].vars.get("env").map(String::as_str),
        Some("staging")
    );
    assert!(has_matching_interceptors(
        &dir.path,
        &enabled_cfg,
        "api.vicanso.dev",
        "/v1/orders",
        false
    ));
    assert!(!has_matching_interceptors(
        &dir.path,
        &enabled_cfg,
        "api.vicanso.dev",
        "/v1/orders",
        true
    ));
    assert!(
        matching_scripts(
            &dir.path,
            &enabled_cfg,
            ScriptRole::Interceptor,
            "cdn.other.test",
            "/v1/orders"
        )
        .is_empty()
    );

    let disabled_cfg = vec![ScriptConfig {
        id: "orders".into(),
        enabled: false,
        vars: BTreeMap::new(),
    }];
    assert!(
        matching_scripts(
            &dir.path,
            &disabled_cfg,
            ScriptRole::Interceptor,
            "api.vicanso.dev",
            "/v1/orders"
        )
        .is_empty()
    );
    assert!(
        matching_scripts(
            &dir.path,
            &disabled_cfg,
            ScriptRole::Inspector,
            "api.vicanso.dev",
            "/v1/orders"
        )
        .is_empty()
    );
    let resolved = resolve_script_by_id(&dir.path, &enabled_cfg, "orders").unwrap();
    assert_eq!(resolved.script_id, "orders");
    assert!(load_and_compile_script_cached(&resolved.script_path).is_ok());
}

#[test]
fn script_circuit_key_normalizes_windows_and_posix_separators() {
    assert_eq!(
        script_circuit_key(Path::new(r"C:\tmp\scripts\orders.tsx")),
        script_circuit_key(Path::new("C:/tmp/scripts/orders.tsx"))
    );
}

#[test]
fn script_registry_caches_empty_dir_and_invalidates_on_mutations() {
    let _gate = crate::script_worker::test_gate::read_permit();
    let dir = TempScriptsDir::new("reg-ttl");
    let ttl = Duration::from_secs(2);
    invalidate_script_registry_for_dir(&dir.path);

    // Missing `scripts/` is cached as empty within TTL (raw fs::write isn't seen until invalidated).
    assert!(
        matching_scripts_with_ttl(
            &dir.path,
            &[],
            ScriptRole::Interceptor,
            "api.vicanso.dev",
            "/v1/orders",
            ttl,
        )
        .is_empty()
    );
    assert!(!has_matching_interceptors_with_ttl(
        &dir.path,
        &[],
        "api.vicanso.dev",
        "/v1/orders",
        false,
        ttl,
    ));

    let raw_dir = scripts_dir(&dir.path);
    fs::create_dir_all(&raw_dir).unwrap();
    fs::write(raw_dir.join("raw.tsx"), default_script_template("raw")).unwrap();
    assert!(!has_matching_interceptors_with_ttl(
        &dir.path,
        &[],
        "api.vicanso.dev",
        "/v1/orders",
        false,
        ttl,
    ));

    // Explicit invalidation (as triggered by ensure_script_types / save / delete / set_scripts) clears the entry.
    ensure_script_types(&dir.path).unwrap();
    assert!(has_matching_interceptors_with_ttl(
        &dir.path,
        &[],
        "api.vicanso.dev",
        "/v1/orders",
        false,
        ttl,
    ));

    // Deleting via save/delete helpers immediately invalidates even inside TTL.
    save_script_file(
        &dir.path,
        "extra.tsx",
        r#"
export const meta = { match: "cdn.vicanso.dev" };
export function onResponse() { return {}; }
"#,
    )
    .unwrap();
    assert!(has_matching_interceptors_with_ttl(
        &dir.path,
        &[],
        "cdn.vicanso.dev",
        "/asset.js",
        true,
        ttl,
    ));
    delete_script_file(&dir.path, "extra.tsx").unwrap();
    assert!(!has_matching_interceptors_with_ttl(
        &dir.path,
        &[],
        "cdn.vicanso.dev",
        "/asset.js",
        true,
        ttl,
    ));
}
