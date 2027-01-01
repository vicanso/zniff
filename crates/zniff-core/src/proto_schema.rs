//! Zero-dependency `.proto` (proto2/proto3) schema parser and Protobuf/gRPC wire decoder.
//!
//! Supports mounting a single `.proto` file or a directory of `.proto` files via the
//! `proto <host[/path]> <schema_path> [req=<pkg.Msg>] [res=<pkg.Msg>]` rule. For standard
//! gRPC `:path` values (`/package.Service/Method`), automatically resolves request and
//! response message definitions without needing external `protoc`.

#[path = "proto_schema_parse.rs"]
mod proto_schema_parse;

#[cfg(test)]
#[path = "proto_schema_tests.rs"]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value, json};

use crate::rules::ProtoSpec;
use crate::session::base64_encode;

use proto_schema_parse::{EnumDef, FieldType, MessageDef, Parser, RpcDef, tokenize};

const MAX_PROTO_FILES: usize = 256;
const MAX_PROTO_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DECODE_DEPTH: usize = 32;
const REGISTRY_CACHE_CAP: usize = 16;
const REGISTRY_CACHE_TTL: Duration = if cfg!(test) {
    Duration::ZERO
} else {
    Duration::from_secs(2)
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoDecodeOutput {
    pub message_name: String,
    pub json_bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct ProtoRegistry {
    messages: HashMap<String, MessageDef>,
    enums: HashMap<String, EnumDef>,
    /// Keyed by `/package.Service/Method` (or `/Service/Method` when no package).
    rpcs: HashMap<String, RpcDef>,
}

impl ProtoRegistry {
    pub fn from_proto_sources<'a>(sources: impl IntoIterator<Item = &'a str>) -> Self {
        let mut reg = Self::default();
        for src in sources {
            let tokens = tokenize(src);
            let mut parser = Parser {
                tokens: &tokens,
                pos: 0,
            };
            parser.parse_file(&mut reg);
        }
        reg
    }

    fn resolve_qualified<'a, T>(
        map: &'a HashMap<String, T>,
        scope: &str,
        raw: &str,
    ) -> Option<(&'a str, &'a T)> {
        let trimmed = raw.trim();
        if let Some(abs) = trimmed.strip_prefix('.') {
            return map.get_key_value(abs).map(|(k, v)| (k.as_str(), v));
        }
        if !scope.is_empty() {
            let mut cur = scope;
            loop {
                let candidate = format!("{cur}.{trimmed}");
                if let Some((k, v)) = map.get_key_value(&candidate) {
                    return Some((k.as_str(), v));
                }
                match cur.rfind('.') {
                    Some(idx) => cur = &cur[..idx],
                    None => break,
                }
            }
        }
        if let Some((k, v)) = map.get_key_value(trimmed) {
            return Some((k.as_str(), v));
        }
        // Fallback suffix match when user omits package prefix in `req=MyMsg`.
        let suffix = format!(".{trimmed}");
        map.iter()
            .find(|(k, _)| k.ends_with(&suffix))
            .map(|(k, v)| (k.as_str(), v))
    }

    fn resolve_message(&self, scope: &str, raw: &str) -> Option<(&str, &MessageDef)> {
        Self::resolve_qualified(&self.messages, scope, raw)
    }

    fn resolve_enum(&self, scope: &str, raw: &str) -> Option<(&str, &EnumDef)> {
        Self::resolve_qualified(&self.enums, scope, raw)
    }

    fn resolve_rpc_message(
        &self,
        flow_path: &str,
        is_response: bool,
    ) -> Option<(&str, &MessageDef)> {
        let clean = flow_path.split('?').next().unwrap_or(flow_path).trim();
        let rpc = self.rpcs.get(clean).or_else(|| {
            // Allow matching `/Service/Method` suffix against `/pkg.Service/Method`.
            let tail = clean.trim_start_matches('/');
            self.rpcs
                .iter()
                .find(|(k, _)| k.trim_start_matches('/').ends_with(tail))
                .map(|(_, v)| v)
        })?;
        let raw_ty = if is_response {
            &rpc.res_type
        } else {
            &rpc.req_type
        };
        self.resolve_message(&rpc.scope, raw_ty)
    }

    pub fn decode_body(
        &self,
        flow_path: &str,
        body: &[u8],
        explicit_type: Option<&str>,
        is_response: bool,
    ) -> Option<ProtoDecodeOutput> {
        self.decode_body_with_encoding(flow_path, body, explicit_type, None, is_response)
    }

    pub fn decode_body_with_encoding(
        &self,
        flow_path: &str,
        body: &[u8],
        explicit_type: Option<&str>,
        grpc_encoding: Option<&str>,
        is_response: bool,
    ) -> Option<ProtoDecodeOutput> {
        if body.is_empty() {
            return None;
        }
        let (msg_name, msg_def) = match explicit_type {
            Some(ty) if !ty.trim().is_empty() => self.resolve_message("", ty)?,
            _ => self.resolve_rpc_message(flow_path, is_response)?,
        };
        let value = if let Some(split) = crate::grpc::split_grpc_frames(body, grpc_encoding)
            && !split.truncated
        {
            if split.frames.len() == 1 {
                let bytes = split.frames[0].payload.as_ref().ok()?;
                decode_message(self, msg_def, bytes, 0)?
            } else {
                let mut arr = Vec::with_capacity(split.frames.len());
                for frame in split.frames {
                    let bytes = frame.payload.as_ref().ok()?;
                    arr.push(decode_message(self, msg_def, bytes, 0)?);
                }
                Value::Array(arr)
            }
        } else {
            decode_message(self, msg_def, body, 0)?
        };
        let json_bytes = serde_json::to_vec_pretty(&value).ok()?;
        Some(ProtoDecodeOutput {
            message_name: msg_name.to_string(),
            json_bytes,
        })
    }

    pub fn decode_single_payload(
        &self,
        flow_path: &str,
        payload: &[u8],
        explicit_type: Option<&str>,
        is_response: bool,
    ) -> Option<ProtoDecodeOutput> {
        let (msg_name, msg_def) = match explicit_type {
            Some(ty) if !ty.trim().is_empty() => self.resolve_message("", ty)?,
            _ => self.resolve_rpc_message(flow_path, is_response)?,
        };
        let value = decode_message(self, msg_def, payload, 0)?;
        let json_bytes = serde_json::to_vec_pretty(&value).ok()?;
        Some(ProtoDecodeOutput {
            message_name: msg_name.to_string(),
            json_bytes,
        })
    }
}

/// Decodes `body` using the first matching `ProtoSpec` that resolves a message definition.
pub fn decode_with_specs(
    specs: &[ProtoSpec],
    flow_path: &str,
    body: &[u8],
    is_response: bool,
) -> Option<ProtoDecodeOutput> {
    decode_with_specs_and_encoding(specs, flow_path, body, None, is_response)
}

/// Decodes `body` with an optional `grpc-encoding` header for compressed gRPC frames.
pub fn decode_with_specs_and_encoding(
    specs: &[ProtoSpec],
    flow_path: &str,
    body: &[u8],
    grpc_encoding: Option<&str>,
    is_response: bool,
) -> Option<ProtoDecodeOutput> {
    if specs.is_empty() || body.is_empty() {
        return None;
    }
    for spec in specs {
        let Some(reg) = load_registry_cached(&spec.schema_path) else {
            continue;
        };
        let explicit = if is_response {
            spec.res_type.as_deref()
        } else {
            spec.req_type.as_deref()
        };
        if let Some(decoded) =
            reg.decode_body_with_encoding(flow_path, body, explicit, grpc_encoding, is_response)
        {
            return Some(decoded);
        }
    }
    None
}

/// Decodes a single unframed protobuf message payload using matching `ProtoSpec` entries.
pub fn decode_payload_with_specs(
    specs: &[ProtoSpec],
    flow_path: &str,
    payload: &[u8],
    is_response: bool,
) -> Option<ProtoDecodeOutput> {
    if specs.is_empty() {
        return None;
    }
    for spec in specs {
        let Some(reg) = load_registry_cached(&spec.schema_path) else {
            continue;
        };
        let explicit = if is_response {
            spec.res_type.as_deref()
        } else {
            spec.req_type.as_deref()
        };
        if let Some(decoded) = reg.decode_single_payload(flow_path, payload, explicit, is_response)
        {
            return Some(decoded);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// File / Directory Loading with mtime Cache
// ---------------------------------------------------------------------------

struct CachedRegistry {
    path: PathBuf,
    fingerprint: (usize, SystemTime),
    checked_at: SystemTime,
    registry: Arc<ProtoRegistry>,
}

fn registry_cache() -> &'static Mutex<Vec<CachedRegistry>> {
    static CACHE: OnceLock<Mutex<Vec<CachedRegistry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

fn collect_proto_files(root: &Path, out: &mut Vec<(PathBuf, SystemTime)>, depth: usize) {
    if depth > 8 || out.len() >= MAX_PROTO_FILES {
        return;
    }
    if root.is_file() {
        if let Ok(meta) = fs::metadata(root)
            && meta.len() <= MAX_PROTO_FILE_BYTES
        {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((root.to_path_buf(), mtime));
        }
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        if out.len() >= MAX_PROTO_FILES {
            break;
        }
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            dirs.push(path);
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("proto"))
            && let Ok(meta) = entry.metadata()
            && meta.len() <= MAX_PROTO_FILE_BYTES
        {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((path, mtime));
        }
    }
    dirs.sort();
    for dir in dirs {
        collect_proto_files(&dir, out, depth + 1);
    }
}

fn load_registry_cached(path: &Path) -> Option<Arc<ProtoRegistry>> {
    load_registry_cached_with_ttl(path, REGISTRY_CACHE_TTL)
}

fn load_registry_cached_with_ttl(path: &Path, ttl: Duration) -> Option<Arc<ProtoRegistry>> {
    if !ttl.is_zero() {
        let cache = registry_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache.iter().find(|c| c.path == path)
            && crate::clock::elapsed(hit.checked_at) < ttl
        {
            return Some(Arc::clone(&hit.registry));
        }
    }
    let mut files = Vec::new();
    collect_proto_files(path, &mut files, 0);
    if files.is_empty() {
        return None;
    }
    let max_mtime = files
        .iter()
        .map(|(_, t)| *t)
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let fp = (files.len(), max_mtime);
    let checked_at = crate::clock::now();
    {
        let mut cache = registry_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache
            .iter_mut()
            .find(|c| c.path == path && c.fingerprint == fp)
        {
            hit.checked_at = checked_at;
            return Some(Arc::clone(&hit.registry));
        }
    }
    let mut texts = Vec::with_capacity(files.len());
    for (file, _) in &files {
        if let Ok(content) = fs::read_to_string(file) {
            texts.push(content);
        }
    }
    let registry = Arc::new(ProtoRegistry::from_proto_sources(
        texts.iter().map(String::as_str),
    ));
    {
        let mut cache = registry_cache().lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|c| c.path != path);
        if cache.len() >= REGISTRY_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(CachedRegistry {
            path: path.to_path_buf(),
            fingerprint: fp,
            checked_at,
            registry: Arc::clone(&registry),
        });
    }
    Some(registry)
}

// ---------------------------------------------------------------------------
// Wire Format Decoding
// ---------------------------------------------------------------------------

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let byte = buf[*pos];
        *pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn zigzag_i32(v: u32) -> i32 {
    ((v >> 1) as i32) ^ -((v & 1) as i32)
}

fn zigzag_i64(v: u64) -> i64 {
    ((v >> 1) as i64) ^ -((v & 1) as i64)
}

fn decode_scalar_varint(reg: &ProtoRegistry, scope: &str, ty: &FieldType, raw: u64) -> Value {
    match ty {
        FieldType::Int32 => json!(raw as i32),
        FieldType::Int64 => json!(raw as i64),
        FieldType::Uint32 => json!(raw as u32),
        FieldType::Uint64 => json!(raw),
        FieldType::Sint32 => json!(zigzag_i32(raw as u32)),
        FieldType::Sint64 => json!(zigzag_i64(raw)),
        FieldType::Bool => json!(raw != 0),
        FieldType::Named(name) => {
            if let Some((_, edef)) = reg.resolve_enum(scope, name)
                && let Some(label) = edef.values.get(&(raw as i32))
            {
                return json!(label);
            }
            json!(raw as i32)
        }
        _ => json!(raw),
    }
}

fn decode_scalar_fixed64(ty: &FieldType, bytes: [u8; 8]) -> Value {
    match ty {
        FieldType::Double => json!(f64::from_le_bytes(bytes)),
        FieldType::Sfixed64 => json!(i64::from_le_bytes(bytes)),
        _ => json!(u64::from_le_bytes(bytes)),
    }
}

fn decode_scalar_fixed32(ty: &FieldType, bytes: [u8; 4]) -> Value {
    match ty {
        FieldType::Float => json!(f32::from_le_bytes(bytes)),
        FieldType::Sfixed32 => json!(i32::from_le_bytes(bytes)),
        _ => json!(u32::from_le_bytes(bytes)),
    }
}

fn decode_packed(
    reg: &ProtoRegistry,
    scope: &str,
    ty: &FieldType,
    slice: &[u8],
) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    let mut pos = 0;
    match ty {
        FieldType::Double | FieldType::Fixed64 | FieldType::Sfixed64 => {
            while pos + 8 <= slice.len() {
                let bytes: [u8; 8] = slice[pos..pos + 8].try_into().ok()?;
                out.push(decode_scalar_fixed64(ty, bytes));
                pos += 8;
            }
            (pos == slice.len()).then_some(out)
        }
        FieldType::Float | FieldType::Fixed32 | FieldType::Sfixed32 => {
            while pos + 4 <= slice.len() {
                let bytes: [u8; 4] = slice[pos..pos + 4].try_into().ok()?;
                out.push(decode_scalar_fixed32(ty, bytes));
                pos += 4;
            }
            (pos == slice.len()).then_some(out)
        }
        _ => {
            while pos < slice.len() {
                let v = read_varint(slice, &mut pos)?;
                out.push(decode_scalar_varint(reg, scope, ty, v));
            }
            Some(out)
        }
    }
}

fn decode_map_entry(
    reg: &ProtoRegistry,
    scope: &str,
    key_ty: &FieldType,
    val_ty: &FieldType,
    slice: &[u8],
    depth: usize,
) -> Option<(String, Value)> {
    let mut pos = 0;
    let mut key_val = Value::String(String::new());
    let mut val_val = Value::Null;
    while pos < slice.len() {
        let tag = read_varint(slice, &mut pos)?;
        let field_num = (tag >> 3) as u32;
        let wire = (tag & 0x7) as u8;
        let target_ty = match field_num {
            1 => Some(key_ty),
            2 => Some(val_ty),
            _ => None,
        };
        let decoded = decode_wire_value(reg, scope, target_ty, wire, slice, &mut pos, depth + 1)?;
        match field_num {
            1 => key_val = decoded,
            2 => val_val = decoded,
            _ => {}
        }
    }
    let key_str = match key_val {
        Value::String(s) => s,
        other => other.to_string(),
    };
    Some((key_str, val_val))
}

fn decode_wire_value(
    reg: &ProtoRegistry,
    scope: &str,
    ty: Option<&FieldType>,
    wire: u8,
    buf: &[u8],
    pos: &mut usize,
    depth: usize,
) -> Option<Value> {
    match wire {
        0 => {
            let v = read_varint(buf, pos)?;
            Some(match ty {
                Some(t) => decode_scalar_varint(reg, scope, t, v),
                None => json!(v),
            })
        }
        1 => {
            if *pos + 8 > buf.len() {
                return None;
            }
            let bytes: [u8; 8] = buf[*pos..*pos + 8].try_into().ok()?;
            *pos += 8;
            Some(match ty {
                Some(t) => decode_scalar_fixed64(t, bytes),
                None => json!(u64::from_le_bytes(bytes)),
            })
        }
        2 => {
            let len = read_varint(buf, pos)? as usize;
            if *pos + len > buf.len() {
                return None;
            }
            let slice = &buf[*pos..*pos + len];
            *pos += len;
            match ty {
                Some(FieldType::String) => {
                    Some(Value::String(String::from_utf8_lossy(slice).into_owned()))
                }
                Some(FieldType::Bytes) => Some(Value::String(base64_encode(slice))),
                Some(FieldType::Named(name)) => {
                    if let Some((_, sub_msg)) = reg.resolve_message(scope, name) {
                        decode_message(reg, sub_msg, slice, depth + 1)
                    } else {
                        Some(Value::String(base64_encode(slice)))
                    }
                }
                _ => match std::str::from_utf8(slice) {
                    Ok(s)
                        if !s
                            .chars()
                            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) =>
                    {
                        Some(Value::String(s.to_string()))
                    }
                    _ => Some(Value::String(base64_encode(slice))),
                },
            }
        }
        5 => {
            if *pos + 4 > buf.len() {
                return None;
            }
            let bytes: [u8; 4] = buf[*pos..*pos + 4].try_into().ok()?;
            *pos += 4;
            Some(match ty {
                Some(t) => decode_scalar_fixed32(t, bytes),
                None => json!(u32::from_le_bytes(bytes)),
            })
        }
        _ => None,
    }
}

fn push_field_value(obj: &mut Map<String, Value>, key: String, val: Value, force_array: bool) {
    if let Some(existing) = obj.get_mut(&key) {
        if let Value::Array(arr) = existing {
            arr.push(val);
        } else {
            let prev = existing.take();
            *existing = Value::Array(vec![prev, val]);
        }
    } else if force_array {
        obj.insert(key, Value::Array(vec![val]));
    } else {
        obj.insert(key, val);
    }
}

fn decode_message(
    reg: &ProtoRegistry,
    msg: &MessageDef,
    buf: &[u8],
    depth: usize,
) -> Option<Value> {
    if depth > MAX_DECODE_DEPTH {
        return None;
    }
    let mut obj = Map::new();
    let mut maps: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut pos = 0usize;

    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field_num = (tag >> 3) as u32;
        let wire = (tag & 0x7) as u8;
        if field_num == 0 {
            return None;
        }
        if let Some(field) = msg.fields.get(&field_num) {
            if wire == 2 {
                if let FieldType::Map { key, val } = &field.ty {
                    let len = read_varint(buf, &mut pos)? as usize;
                    if pos + len > buf.len() {
                        return None;
                    }
                    let slice = &buf[pos..pos + len];
                    pos += len;
                    let (mk, mv) = decode_map_entry(reg, &msg.full_name, key, val, slice, depth)?;
                    maps.entry(field.name.clone()).or_default().insert(mk, mv);
                    continue;
                }
                if field.repeated && field.ty.is_packable_scalar(reg, &msg.full_name) {
                    let len = read_varint(buf, &mut pos)? as usize;
                    if pos + len > buf.len() {
                        return None;
                    }
                    let slice = &buf[pos..pos + len];
                    pos += len;
                    let vals = decode_packed(reg, &msg.full_name, &field.ty, slice)?;
                    for v in vals {
                        push_field_value(&mut obj, field.name.clone(), v, true);
                    }
                    continue;
                }
            }
            let val = decode_wire_value(
                reg,
                &msg.full_name,
                Some(&field.ty),
                wire,
                buf,
                &mut pos,
                depth,
            )?;
            push_field_value(&mut obj, field.name.clone(), val, field.repeated);
        } else {
            let val = decode_wire_value(reg, &msg.full_name, None, wire, buf, &mut pos, depth)?;
            push_field_value(&mut obj, format!("_unknown_{field_num}"), val, false);
        }
    }

    for (name, map_obj) in maps {
        obj.insert(name, Value::Object(map_obj));
    }
    Some(Value::Object(obj))
}
