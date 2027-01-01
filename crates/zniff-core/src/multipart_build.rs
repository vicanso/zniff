//! Deterministic RFC 7578 `multipart/form-data` request body and header builder.
//!
//! Shared across desktop, CLI, and `wasm32` targets; filesystem reads are gated
//! under `#[cfg(not(target_arch = "wasm32"))]`.

use crate::i18n::{Lang, t};
use crate::present::{CurlFormPart, CurlFormPartKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultipartPartKind {
    Text,
    File,
}

impl From<CurlFormPartKind> for MultipartPartKind {
    fn from(kind: CurlFormPartKind) -> Self {
        match kind {
            CurlFormPartKind::Text => Self::Text,
            CurlFormPartKind::File => Self::File,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartPart {
    pub name: String,
    pub kind: MultipartPartKind,
    pub value: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
}

impl MultipartPart {
    pub fn text(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: MultipartPartKind::Text,
            value: value.into(),
            filename: None,
            content_type: None,
        }
    }

    pub fn file(name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: MultipartPartKind::File,
            value: path.into(),
            filename: None,
            content_type: None,
        }
    }

    pub fn from_curl(part: &CurlFormPart) -> Self {
        Self {
            name: part.name.clone(),
            kind: MultipartPartKind::from(part.kind),
            value: part.value.clone(),
            filename: part.filename.clone(),
            content_type: part.content_type.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartPartSource<'a> {
    pub name: &'a str,
    pub filename: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub payload: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltMultipart {
    pub boundary: String,
    pub content_type: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultipartBuildError {
    EmptyParts,
    EmptyFieldName {
        index: usize,
    },
    EmptyFilePath {
        index: usize,
        field_name: String,
    },
    FileRead {
        index: usize,
        field_name: String,
        path: String,
        reason: String,
    },
    FilesUnsupportedOnWasm {
        index: usize,
        field_name: String,
        path: String,
    },
    InvalidBoundary,
}

impl MultipartBuildError {
    pub fn message(&self, lang: Lang) -> String {
        match self {
            Self::EmptyParts => t(
                lang,
                "请至少添加一个表单字段。",
                "Add at least one multipart field.",
            )
            .to_string(),
            Self::EmptyFieldName { index } => {
                let n = index + 1;
                match lang {
                    Lang::Zh => format!("第 {n} 项的字段名不能为空。"),
                    Lang::En => format!("Part #{n} field name cannot be empty."),
                }
            }
            Self::EmptyFilePath { index, field_name } => {
                let n = index + 1;
                match lang {
                    Lang::Zh => format!("第 {n} 项（{field_name}）未指定文件路径。"),
                    Lang::En => format!("Part #{n} ({field_name}) is missing a file path."),
                }
            }
            Self::FileRead {
                index,
                field_name,
                path,
                reason,
            } => {
                let n = index + 1;
                match lang {
                    Lang::Zh => {
                        format!("无法读取第 {n} 项（{field_name}）文件 {path}：{reason}")
                    }
                    Lang::En => {
                        format!("Cannot read file for part #{n} ({field_name}) at {path}: {reason}")
                    }
                }
            }
            Self::FilesUnsupportedOnWasm {
                index,
                field_name,
                path,
            } => {
                let n = index + 1;
                match lang {
                    Lang::Zh => format!(
                        "Web 控制台无法读取本地文件（第 {n} 项 {field_name}: {path}），请改用文本字段或在桌面端发送。"
                    ),
                    Lang::En => format!(
                        "Web console cannot read local files (part #{n} {field_name}: {path}); use a text field or send from the desktop app."
                    ),
                }
            }
            Self::InvalidBoundary => t(
                lang,
                "无效的 multipart boundary。",
                "Invalid multipart boundary.",
            )
            .to_string(),
        }
    }
}

impl std::fmt::Display for MultipartBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message(Lang::En))
    }
}

impl std::error::Error for MultipartBuildError {}

/// Encodes `parts` into a deterministic RFC 7578 `multipart/form-data` body
/// and `Content-Type` header value, reading any attached files from disk on
/// non-`wasm32` targets.
pub fn build_multipart_body(
    parts: &[MultipartPart],
) -> Result<BuiltMultipart, MultipartBuildError> {
    build_multipart_inner(parts, None)
}

/// Same as [`build_multipart_body`], using a caller-supplied boundary string.
pub fn build_multipart_body_with_boundary(
    parts: &[MultipartPart],
    boundary: &str,
) -> Result<BuiltMultipart, MultipartBuildError> {
    build_multipart_inner(parts, Some(boundary))
}

/// Encodes pre-resolved byte slices into a deterministic RFC 7578 `multipart/form-data` payload.
pub fn build_multipart_from_sources(
    parts: &[MultipartPartSource<'_>],
    boundary: Option<&str>,
) -> Result<BuiltMultipart, MultipartBuildError> {
    if parts.is_empty() {
        return Err(MultipartBuildError::EmptyParts);
    }
    for (index, part) in parts.iter().enumerate() {
        if part.name.trim().is_empty() {
            return Err(MultipartBuildError::EmptyFieldName { index });
        }
    }
    let resolved_boundary = match boundary {
        Some(b) => {
            validate_boundary(b)?;
            b.to_string()
        }
        None => derive_deterministic_boundary(parts),
    };
    let mut body = Vec::new();
    for part in parts {
        append_part(&mut body, &resolved_boundary, part);
    }
    body.extend_from_slice(b"--");
    body.extend_from_slice(resolved_boundary.as_bytes());
    body.extend_from_slice(b"--\r\n");
    let content_type = format!("multipart/form-data; boundary={resolved_boundary}");
    Ok(BuiltMultipart {
        boundary: resolved_boundary,
        content_type,
        body,
    })
}

/// Extracts the filename component from a Unix or Windows file path.
pub fn basename_for_path(path: &str) -> &str {
    path.trim()
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or("file")
}

/// Infers a sensible default MIME type for an attached file's extension.
pub fn infer_file_content_type(filename: &str) -> &'static str {
    let ext = filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "txt" | "log" | "md" => "text/plain; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json",
        "xml" => "application/xml",
        "csv" => "text/csv; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        _ => "application/octet-stream",
    }
}

/// Replaces or inserts `Content-Type` with `content_type` and strips stale `Content-Length`.
pub fn apply_multipart_content_type(
    headers: Vec<(String, String)>,
    content_type: &str,
) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(headers.len() + 1);
    let mut inserted = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if name.eq_ignore_ascii_case("content-type") {
            if !inserted {
                out.push(("Content-Type".to_string(), content_type.to_string()));
                inserted = true;
            }
            continue;
        }
        out.push((name, value));
    }
    if !inserted {
        out.push(("Content-Type".to_string(), content_type.to_string()));
    }
    out
}

struct OwnedPart {
    name: String,
    filename: Option<String>,
    content_type: Option<String>,
    payload: Vec<u8>,
}

fn build_multipart_inner(
    parts: &[MultipartPart],
    boundary: Option<&str>,
) -> Result<BuiltMultipart, MultipartBuildError> {
    if parts.is_empty() {
        return Err(MultipartBuildError::EmptyParts);
    }
    let mut resolved = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        resolved.push(resolve_part(index, part)?);
    }
    let borrowed: Vec<MultipartPartSource<'_>> = resolved
        .iter()
        .map(|p| MultipartPartSource {
            name: &p.name,
            filename: p.filename.as_deref(),
            content_type: p.content_type.as_deref(),
            payload: &p.payload,
        })
        .collect();
    build_multipart_from_sources(&borrowed, boundary)
}

fn resolve_part(index: usize, part: &MultipartPart) -> Result<OwnedPart, MultipartBuildError> {
    let name = part.name.trim().to_string();
    if name.is_empty() {
        return Err(MultipartBuildError::EmptyFieldName { index });
    }
    let clean_ct = part
        .content_type
        .as_deref()
        .map(sanitize_header_val)
        .filter(|s| !s.is_empty());
    let clean_filename = part
        .filename
        .as_deref()
        .map(sanitize_header_val)
        .filter(|s| !s.is_empty());
    match part.kind {
        MultipartPartKind::Text => Ok(OwnedPart {
            name,
            filename: clean_filename,
            content_type: clean_ct,
            payload: part.value.as_bytes().to_vec(),
        }),
        MultipartPartKind::File => {
            let path = part.value.trim();
            if path.is_empty() {
                return Err(MultipartBuildError::EmptyFilePath {
                    index,
                    field_name: name,
                });
            }
            let payload = read_part_file(index, &name, path)?;
            let fname = clean_filename.unwrap_or_else(|| basename_for_path(path).to_string());
            let ct = clean_ct.unwrap_or_else(|| infer_file_content_type(&fname).to_string());
            Ok(OwnedPart {
                name,
                filename: Some(fname),
                content_type: Some(ct),
                payload,
            })
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_part_file(
    index: usize,
    field_name: &str,
    path: &str,
) -> Result<Vec<u8>, MultipartBuildError> {
    std::fs::read(path).map_err(|err| MultipartBuildError::FileRead {
        index,
        field_name: field_name.to_string(),
        path: path.to_string(),
        reason: err.to_string(),
    })
}

#[cfg(target_arch = "wasm32")]
fn read_part_file(
    index: usize,
    field_name: &str,
    path: &str,
) -> Result<Vec<u8>, MultipartBuildError> {
    Err(MultipartBuildError::FilesUnsupportedOnWasm {
        index,
        field_name: field_name.to_string(),
        path: path.to_string(),
    })
}

fn validate_boundary(boundary: &str) -> Result<(), MultipartBuildError> {
    if boundary.is_empty()
        || boundary.len() > 70
        || boundary
            .bytes()
            .any(|b| b < 0x20 || b == 0x7f || matches!(b, b'\r' | b'\n' | b'"'))
    {
        return Err(MultipartBuildError::InvalidBoundary);
    }
    Ok(())
}

fn fnv1a_step(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn derive_deterministic_boundary(parts: &[MultipartPartSource<'_>]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for part in parts {
        hash = fnv1a_step(hash, part.name.as_bytes());
        hash = fnv1a_step(hash, &[0x1f]);
        if let Some(f) = part.filename {
            hash = fnv1a_step(hash, f.as_bytes());
        }
        hash = fnv1a_step(hash, &[0x1f]);
        if let Some(ct) = part.content_type {
            hash = fnv1a_step(hash, ct.as_bytes());
        }
        hash = fnv1a_step(hash, &[0x1e]);
        hash = fnv1a_step(hash, part.payload);
        hash = fnv1a_step(hash, &[0x1d]);
    }
    loop {
        let candidate = format!("----zniffFormBoundary{hash:016x}");
        let marker = format!("--{candidate}");
        let needle = marker.as_bytes();
        let collides = parts.iter().any(|part| {
            part.payload
                .windows(needle.len())
                .any(|window| window == needle)
        });
        if !collides {
            return candidate;
        }
        hash = hash.wrapping_add(1);
    }
}

fn append_part(out: &mut Vec<u8>, boundary: &str, part: &MultipartPartSource<'_>) {
    out.extend_from_slice(b"--");
    out.extend_from_slice(boundary.as_bytes());
    out.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
    out.extend_from_slice(escape_disposition_param(part.name).as_bytes());
    out.push(b'"');
    if let Some(filename) = part.filename {
        out.extend_from_slice(b"; filename=\"");
        out.extend_from_slice(escape_disposition_param(filename).as_bytes());
        out.push(b'"');
    }
    out.extend_from_slice(b"\r\n");
    if let Some(ct) = part.content_type {
        let clean = sanitize_header_val(ct);
        if !clean.is_empty() {
            out.extend_from_slice(b"Content-Type: ");
            out.extend_from_slice(clean.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(part.payload);
    out.extend_from_slice(b"\r\n");
}

fn escape_disposition_param(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' => {}
            '"' => out.push_str("%22"),
            other => out.push(other),
        }
    }
    out
}

fn sanitize_header_val(raw: &str) -> String {
    raw.trim().replace(['\r', '\n'], "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::present::{multipart_pairs, parse_curl};

    #[test]
    fn builds_deterministic_text_parts_and_avoids_payload_boundary_collision() {
        let parts = vec![
            MultipartPart {
                name: "meta".into(),
                kind: MultipartPartKind::Text,
                value: r#"{"host":"api.vicanso.dev"}"#.into(),
                filename: None,
                content_type: Some("application/json".into()),
            },
            MultipartPart::text("note", "hello multipart"),
        ];
        let a = build_multipart_body(&parts).expect("build a");
        let b = build_multipart_body(&parts).expect("build b");
        assert_eq!(a, b);
        assert!(a.content_type.starts_with("multipart/form-data; boundary="));
        let pairs = multipart_pairs(Some(&a.content_type), &a.body).expect("parse multipart");
        assert_eq!(
            pairs,
            vec![
                ("meta".into(), r#"{"host":"api.vicanso.dev"}"#.into()),
                ("note".into(), "hello multipart".into()),
            ]
        );

        let fixed = build_multipart_from_sources(
            &[MultipartPartSource {
                name: "probe",
                filename: None,
                content_type: None,
                payload: b"body-text",
            }],
            None,
        )
        .unwrap();
        let colliding = MultipartPart::text(
            "probe",
            format!("contains --{} inside payload", fixed.boundary),
        );
        let avoided = build_multipart_body(&[colliding]).unwrap();
        assert_ne!(avoided.boundary, fixed.boundary);
        let parsed = multipart_pairs(Some(&avoided.content_type), &avoided.body).unwrap();
        assert_eq!(parsed.len(), 1);
    }

    #[test]
    fn validation_and_header_replacement_cover_empty_and_wasm_errors() {
        assert_eq!(
            build_multipart_body(&[]),
            Err(MultipartBuildError::EmptyParts)
        );
        assert_eq!(
            build_multipart_body(&[MultipartPart::text(" ", "x")]),
            Err(MultipartBuildError::EmptyFieldName { index: 0 })
        );
        assert_eq!(
            build_multipart_body(&[MultipartPart::file("doc", "  ")]),
            Err(MultipartBuildError::EmptyFilePath {
                index: 0,
                field_name: "doc".into(),
            })
        );
        assert_eq!(
            build_multipart_body_with_boundary(&[MultipartPart::text("k", "v")], "bad\r\n"),
            Err(MultipartBuildError::InvalidBoundary)
        );

        let headers = vec![
            ("Accept".into(), "application/json".into()),
            ("Content-Type".into(), "application/json".into()),
            ("Content-Length".into(), "42".into()),
            ("X-Trace".into(), "vicanso".into()),
        ];
        let next = apply_multipart_content_type(headers, "multipart/form-data; boundary=abc123");
        assert_eq!(
            next,
            vec![
                ("Accept".into(), "application/json".into()),
                (
                    "Content-Type".into(),
                    "multipart/form-data; boundary=abc123".into()
                ),
                ("X-Trace".into(), "vicanso".into()),
            ]
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn builds_text_and_file_parts_from_curl_and_reports_missing_files() {
        let dir = std::env::temp_dir().join(format!("zniff-mp-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img_path = dir.join("avatar.png");
        let raw_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        std::fs::write(&img_path, raw_png).unwrap();

        let cmd = format!(
            "curl -F 'scene=profile' -F 'file=@{};filename=me.png' https://api.vicanso.dev/upload",
            img_path.display()
        );
        let parsed = parse_curl(&cmd).expect("curl -F");
        assert_eq!(parsed.method, "POST");
        let parts: Vec<MultipartPart> = parsed
            .form_parts
            .iter()
            .map(MultipartPart::from_curl)
            .collect();
        let built = build_multipart_body(&parts).expect("build multipart");
        let body_str = String::from_utf8_lossy(&built.body);
        assert!(body_str.contains("name=\"scene\"\r\n\r\nprofile\r\n"));
        assert!(body_str.contains("name=\"file\"; filename=\"me.png\"\r\nContent-Type: image/png"));
        assert!(built.body.windows(raw_png.len()).any(|w| w == raw_png));
        let summary = multipart_pairs(Some(&built.content_type), &built.body).unwrap();
        assert_eq!(summary[0], ("scene".into(), "profile".into()));
        assert_eq!(summary[1].0, "file");
        assert!(summary[1].1.contains("me.png"));

        let missing = dir.join("does-not-exist.bin");
        let err = build_multipart_body(&[MultipartPart::file(
            "attachment",
            missing.display().to_string(),
        )])
        .unwrap_err();
        assert!(matches!(err, MultipartBuildError::FileRead { .. }));
        assert!(err.message(Lang::Zh).contains("attachment"));
        assert!(err.message(Lang::En).contains("attachment"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
