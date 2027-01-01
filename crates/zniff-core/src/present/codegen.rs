//! Client code snippets and typed model generators (cURL, Fetch, Python, Rust, Go, TypeScript).

use crate::session::Flow;

pub fn curl_command(flow: &Flow) -> String {
    let mut command = format!(
        "curl -X {} {}",
        shell_quote(&flow.method),
        shell_quote(&flow.url)
    );
    for (name, value) in &flow.request_headers {
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("host")
            || name.eq_ignore_ascii_case("proxy-connection")
            || name.eq_ignore_ascii_case("proxy-authorization")
        {
            continue;
        }
        command.push_str(" -H ");
        command.push_str(&shell_quote(&format!("{name}: {value}")));
    }
    if !flow.request_body.is_empty()
        && let Ok(text) = std::str::from_utf8(&flow.request_body)
    {
        command.push_str(" --data-binary ");
        command.push_str(&shell_quote(text));
    }
    command
}

/// Generates a `curl` command targeting `flow` via zniff's inbound `socks5h://` capture proxy.
pub fn curl_socks5_command(flow: &Flow, port: u16, proxy_auth: &str) -> String {
    let proxy = super::socks5_proxy_url(port, proxy_auth);
    format!("{} -x {}", curl_command(flow), shell_quote(&proxy))
}

pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn fetch_snippet(flow: &Flow) -> String {
    let headers = copy_headers(&flow.request_headers);
    let mut lines = vec![
        format!("fetch({}, {{", js_string(&flow.url)),
        format!("  method: {},", js_string(&flow.method)),
    ];
    if headers.is_empty() {
        lines.push("  headers: {},".into());
    } else {
        lines.push("  headers: {".into());
        for (name, value) in &headers {
            lines.push(format!("    {}: {},", js_string(name), js_string(value)));
        }
        lines.push("  },".into());
    }
    if let Ok(text) = std::str::from_utf8(&flow.request_body)
        && !text.is_empty()
    {
        lines.push(format!("  body: {},", js_string(text)));
    }
    lines.push("});".into());
    lines.join("\n")
}

pub fn python_requests(flow: &Flow) -> String {
    let headers = copy_headers(&flow.request_headers);
    let mut lines = vec![
        "import requests".into(),
        "requests.request(".into(),
        format!("    {},", py_string(&flow.method)),
        format!("    {},", py_string(&flow.url)),
    ];
    if !headers.is_empty() {
        lines.push("    headers={".into());
        for (name, value) in &headers {
            lines.push(format!(
                "        {}: {},",
                py_string(name),
                py_string(value)
            ));
        }
        lines.push("    },".into());
    }
    if let Ok(text) = std::str::from_utf8(&flow.request_body)
        && !text.is_empty()
    {
        lines.push(format!("    data={},", py_string(text)));
    }
    lines.push(")".into());
    lines.join("\n")
}

/// A shallow TypeScript interface for a JSON object or array. Nested objects
/// become sibling interfaces. Anything else returns `None`.
pub fn typescript_interface(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    if !value.is_object() && !value.is_array() {
        return None;
    }
    let mut types = TsGen::default();
    if value.is_array() {
        let root = types.emit("Item", &value);
        types.blocks.push(format!("export type Response = {root};"));
    } else {
        types.emit("Response", &value);
    }
    Some(types.blocks.join("\n"))
}

pub fn rust_reqwest(flow: &Flow) -> String {
    let headers = copy_headers(&flow.request_headers);
    let method = flow.method.to_ascii_uppercase();
    let method_expr = match method.as_str() {
        "GET" => "reqwest::Method::GET".to_string(),
        "POST" => "reqwest::Method::POST".to_string(),
        "PUT" => "reqwest::Method::PUT".to_string(),
        "DELETE" => "reqwest::Method::DELETE".to_string(),
        "PATCH" => "reqwest::Method::PATCH".to_string(),
        "HEAD" => "reqwest::Method::HEAD".to_string(),
        "OPTIONS" => "reqwest::Method::OPTIONS".to_string(),
        _ => format!(
            "reqwest::Method::from_bytes({}.as_bytes())?",
            rust_string(&flow.method)
        ),
    };
    let mut lines = vec![
        "let client = reqwest::Client::new();".into(),
        format!(
            "let response = client\n    .request({method_expr}, {})",
            rust_string(&flow.url)
        ),
    ];
    for (name, value) in &headers {
        lines.push(format!(
            "    .header({}, {})",
            rust_string(name),
            rust_string(value)
        ));
    }
    if let Ok(text) = std::str::from_utf8(&flow.request_body)
        && !text.is_empty()
    {
        lines.push(format!("    .body({})", rust_string(text)));
    }
    lines.push("    .send()\n    .await?;".into());
    lines.join("\n")
}

pub fn go_http(flow: &Flow) -> String {
    let headers = copy_headers(&flow.request_headers);
    let body_text = std::str::from_utf8(&flow.request_body)
        .ok()
        .filter(|t| !t.is_empty());
    let mut lines = vec![
        "package main".into(),
        "".into(),
        "import (".into(),
        "\t\"net/http\"".into(),
    ];
    if body_text.is_some() {
        lines.push("\t\"strings\"".into());
    }
    lines.extend([
        ")".into(),
        "".into(),
        "func doRequest() (*http.Response, error) {".into(),
    ]);
    let body_arg = match body_text {
        Some(text) => format!("strings.NewReader({})", js_string(text)),
        None => "nil".to_string(),
    };
    lines.push(format!(
        "\treq, err := http.NewRequest({}, {}, {body_arg})",
        js_string(&flow.method),
        js_string(&flow.url)
    ));
    lines.push("\tif err != nil {\n\t\treturn nil, err\n\t}".into());
    for (name, value) in &headers {
        lines.push(format!(
            "\treq.Header.Set({}, {})",
            js_string(name),
            js_string(value)
        ));
    }
    lines.push("\treturn http.DefaultClient.Do(req)".into());
    lines.push("}".into());
    lines.join("\n")
}

/// Generates Rust `#[derive(Debug, Clone, Serialize, Deserialize)]` structs
/// from a JSON object or array. Nested objects become sibling structs.
pub fn rust_serde_struct(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    if !value.is_object() && !value.is_array() {
        return None;
    }
    let mut gen_state = RustStructGen::default();
    if value.is_array() {
        let root = gen_state.emit("Item", &value);
        gen_state
            .blocks
            .push(format!("pub type Response = {root};"));
    } else {
        gen_state.emit("Response", &value);
    }
    Some(format!(
        "use serde::{{Deserialize, Serialize}};\n\n{}",
        gen_state.blocks.join("\n\n")
    ))
}

fn copy_headers(headers: &[(String, String)]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            !name.eq_ignore_ascii_case("host")
                && !name.eq_ignore_ascii_case("content-length")
                && !name.eq_ignore_ascii_case("connection")
                && !name.eq_ignore_ascii_case("proxy-connection")
                && !name.eq_ignore_ascii_case("proxy-authorization")
        })
        .cloned()
        .collect()
}

fn js_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

pub fn rust_string(text: &str) -> String {
    format!("{text:?}")
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn py_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                use std::fmt::Write;
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

#[derive(Default)]
struct TsGen {
    blocks: Vec<String>,
    used: Vec<String>,
}

impl TsGen {
    fn emit(&mut self, name: &str, value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::Object(map) => {
                let iface = self.fresh(name);
                let mut fields = String::new();
                for (key, child) in map {
                    let child_name = pascal(key);
                    let ty = self.emit(&child_name, child);
                    fields.push_str(&format!("  {}: {ty};\n", ts_key(key)));
                }
                self.blocks
                    .push(format!("export interface {iface} {{\n{fields}}}"));
                iface
            }
            serde_json::Value::Array(items) => {
                let inner = items
                    .first()
                    .map(|item| self.emit(name, item))
                    .unwrap_or_else(|| "unknown".into());
                format!("{inner}[]")
            }
            serde_json::Value::String(_) => "string".into(),
            serde_json::Value::Number(_) => "number".into(),
            serde_json::Value::Bool(_) => "boolean".into(),
            serde_json::Value::Null => "null".into(),
        }
    }

    fn fresh(&mut self, name: &str) -> String {
        let base = if name.is_empty() { "Value" } else { name };
        let mut candidate = base.to_string();
        let mut n = 2;
        while self.used.iter().any(|used| used == &candidate) {
            candidate = format!("{base}{n}");
            n += 1;
        }
        self.used.push(candidate.clone());
        candidate
    }
}

fn pascal(key: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                out.extend(ch.to_uppercase());
                upper = false;
            } else {
                out.push(ch);
            }
        } else {
            upper = true;
        }
    }
    if out.is_empty() {
        "Value".into()
    } else if out.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        format!("N{out}")
    } else {
        out
    }
}

fn ts_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(index, ch)| ch.is_ascii_alphanumeric() || ch == '_' || (ch == '$' && index == 0))
        && !key.chars().next().is_some_and(|ch| ch.is_ascii_digit())
    {
        key.to_string()
    } else {
        js_string(key)
    }
}

#[derive(Default)]
struct RustStructGen {
    blocks: Vec<String>,
    used: Vec<String>,
}

impl RustStructGen {
    fn emit(&mut self, name: &str, value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::Object(map) => {
                let struct_name = self.fresh(name);
                let mut fields = String::new();
                let mut seen_fields: Vec<String> = Vec::new();
                for (key, child) in map {
                    let child_name = pascal(key);
                    let ty = self.emit(&child_name, child);
                    let (mut ident, mut needs_rename) = rust_field_ident(key);
                    let base_ident = ident.trim_start_matches("r#").to_string();
                    let mut suffix = 2;
                    while seen_fields.contains(&ident) {
                        ident = format!("{base_ident}_{suffix}");
                        needs_rename = true;
                        suffix += 1;
                    }
                    seen_fields.push(ident.clone());
                    if needs_rename {
                        fields.push_str(&format!("    #[serde(rename = {})]\n", rust_string(key)));
                    }
                    fields.push_str(&format!("    pub {ident}: {ty},\n"));
                }
                self.blocks.push(format!(
                    "#[derive(Debug, Clone, Serialize, Deserialize)]\npub struct {struct_name} {{\n{fields}}}"
                ));
                struct_name
            }
            serde_json::Value::Array(items) => {
                let inner = items
                    .first()
                    .map(|item| self.emit(name, item))
                    .unwrap_or_else(|| "serde_json::Value".into());
                format!("Vec<{inner}>")
            }
            serde_json::Value::String(_) => "String".into(),
            serde_json::Value::Number(num) => {
                if num.is_i64() {
                    "i64".into()
                } else if num.is_u64() {
                    "u64".into()
                } else {
                    "f64".into()
                }
            }
            serde_json::Value::Bool(_) => "bool".into(),
            serde_json::Value::Null => "Option<serde_json::Value>".into(),
        }
    }

    fn fresh(&mut self, name: &str) -> String {
        const RESERVED_TYPES: &[&str] = &[
            "String",
            "Vec",
            "Option",
            "Result",
            "Box",
            "Serialize",
            "Deserialize",
            "Self",
            "Copy",
            "Clone",
            "Debug",
            "Default",
            "Drop",
            "Send",
            "Sync",
            "Sized",
            "ToOwned",
            "ToString",
            "Fn",
            "FnMut",
            "FnOnce",
        ];
        let raw_base = if name.is_empty() { "Value" } else { name };
        let base_owned;
        let base = if RESERVED_TYPES.contains(&raw_base) {
            base_owned = format!("{raw_base}Value");
            base_owned.as_str()
        } else {
            raw_base
        };
        let mut candidate = base.to_string();
        let mut n = 2;
        while self.used.iter().any(|used| used == &candidate) {
            candidate = format!("{base}{n}");
            n += 1;
        }
        self.used.push(candidate.clone());
        candidate
    }
}

fn rust_field_ident(key: &str) -> (String, bool) {
    let mut snake = String::new();
    let mut prev_lower_or_digit = false;
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() {
                if prev_lower_or_digit && !snake.ends_with('_') {
                    snake.push('_');
                }
                snake.push(ch.to_ascii_lowercase());
                prev_lower_or_digit = false;
            } else {
                snake.push(ch);
                prev_lower_or_digit = true;
            }
        } else {
            if !snake.is_empty() && !snake.ends_with('_') {
                snake.push('_');
            }
            prev_lower_or_digit = false;
        }
    }
    let clean = snake.trim_matches('_').to_string();
    let mut ident = if clean.is_empty() {
        "field".to_string()
    } else if clean.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        format!("f_{clean}")
    } else {
        clean
    };
    const RUST_KEYWORDS: &[&str] = &[
        "as", "async", "await", "box", "break", "const", "continue", "crate", "dyn", "else",
        "enum", "extern", "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro",
        "match", "mod", "move", "mut", "priv", "pub", "ref", "return", "self", "Self", "static",
        "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while", "yield",
    ];
    let raw_needed = RUST_KEYWORDS.contains(&ident.as_str());
    let rename_needed = ident != key;
    if raw_needed {
        if matches!(ident.as_str(), "self" | "Self" | "super" | "crate") {
            ident.push('_');
            return (ident, true);
        }
        ident = format!("r#{ident}");
    }
    (ident, rename_needed)
}

/// Target runtime selector for expanded CA trust + proxy environment snippets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeSnippetTarget {
    Jvm,
    Python,
    Node,
    Go,
    Curl,
}

impl RuntimeSnippetTarget {
    /// Canonical display order for runtime selector pills in Connect Hub.
    pub const ALL: [Self; 5] = [Self::Jvm, Self::Python, Self::Node, Self::Go, Self::Curl];

    /// Short tab label rendered in both languages.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Jvm => "JVM",
            Self::Python => "Python",
            Self::Node => "Node",
            Self::Go => "Go",
            Self::Curl => "cURL",
        }
    }
}

/// Inputs for generating runtime CA + proxy environment exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeEnvSpec<'a> {
    pub port: u16,
    pub cert_path: &'a str,
    pub proxy_auth: &'a str,
    pub truststore_path: Option<&'a str>,
}

/// Derives the default sibling `zniff-jvm-truststore.p12` display path alongside `cert_path`.
pub fn jvm_truststore_display_path(cert_path: &str) -> String {
    let trimmed = cert_path.trim();
    if let Some(prefix) = trimmed.strip_suffix("ca.crt") {
        format!("{prefix}zniff-jvm-truststore.p12")
    } else if let Some(prefix) = trimmed.strip_suffix("zniff-ca.crt") {
        format!("{prefix}zniff-jvm-truststore.p12")
    } else if let Some((dir, _)) = trimmed.rsplit_once(['/', '\\']) {
        let sep = if trimmed.contains('\\') && !trimmed.contains('/') {
            '\\'
        } else {
            '/'
        };
        format!("{dir}{sep}zniff-jvm-truststore.p12")
    } else {
        "./zniff-jvm-truststore.p12".to_string()
    }
}

fn format_jvm_truststore_flag_path(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        format!("\"{}\"", path.replace('"', "\\\""))
    } else {
        path.to_string()
    }
}

/// Formats JVM proxy + PKCS12 truststore system properties for `JAVA_TOOL_OPTIONS`,
/// `GRADLE_OPTS`, and `MAVEN_OPTS`.
pub fn jvm_truststore_java_tool_options(port: u16, truststore_path: &str) -> String {
    let ts_flag = format_jvm_truststore_flag_path(truststore_path.trim());
    format!(
        "-Dhttp.proxyHost=127.0.0.1 -Dhttp.proxyPort={port} \
         -Dhttps.proxyHost=127.0.0.1 -Dhttps.proxyPort={port} \
         -Djavax.net.ssl.trustStore={ts_flag} \
         -Djavax.net.ssl.trustStorePassword=changeit \
         -Djavax.net.ssl.trustStoreType=PKCS12"
    )
}

/// Builds targeted proxy and CA environment `(NAME, VALUE)` pairs for `target`.
pub fn runtime_ca_env_vars(
    target: RuntimeSnippetTarget,
    spec: &RuntimeEnvSpec<'_>,
) -> Vec<(&'static str, String)> {
    let http_proxy = super::local_proxy_url("http", spec.port, spec.proxy_auth);
    let cert = spec.cert_path.trim();
    let mut vars = vec![
        ("HTTP_PROXY", http_proxy.clone()),
        ("HTTPS_PROXY", http_proxy.clone()),
        ("ALL_PROXY", http_proxy.clone()),
    ];
    match target {
        RuntimeSnippetTarget::Jvm => {
            let ts = spec
                .truststore_path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| jvm_truststore_display_path(cert));
            let opts = jvm_truststore_java_tool_options(spec.port, &ts);
            vars.push(("JAVA_TOOL_OPTIONS", opts.clone()));
            vars.push(("GRADLE_OPTS", opts.clone()));
            vars.push(("MAVEN_OPTS", opts));
        }
        RuntimeSnippetTarget::Python => {
            vars.push(("PIP_CERT", cert.to_string()));
            vars.push(("REQUESTS_CA_BUNDLE", cert.to_string()));
            vars.push(("SSL_CERT_FILE", cert.to_string()));
        }
        RuntimeSnippetTarget::Node => {
            vars.push(("NODE_EXTRA_CA_CERTS", cert.to_string()));
            vars.push(("NODE_USE_ENV_PROXY", "1".to_string()));
            vars.push(("DENO_CERT", cert.to_string()));
        }
        RuntimeSnippetTarget::Go => {
            vars.push(("SSL_CERT_FILE", cert.to_string()));
            vars.push(("GIT_SSL_CAINFO", cert.to_string()));
            vars.push(("CURL_CA_BUNDLE", cert.to_string()));
        }
        RuntimeSnippetTarget::Curl => {
            vars.splice(
                0..0,
                [
                    ("http_proxy", http_proxy.clone()),
                    ("https_proxy", http_proxy.clone()),
                    ("all_proxy", http_proxy),
                ],
            );
            vars.push(("CURL_CA_BUNDLE", cert.to_string()));
            vars.push(("GIT_SSL_CAINFO", cert.to_string()));
            vars.push(("SSL_CERT_FILE", cert.to_string()));
        }
    }
    vars
}

/// Renders shell `export NAME=...` lines for `target` with safe quoting.
pub fn runtime_ca_env_exports(target: RuntimeSnippetTarget, spec: &RuntimeEnvSpec<'_>) -> String {
    super::format_proxy_env_exports(runtime_ca_env_vars(target, spec))
}
