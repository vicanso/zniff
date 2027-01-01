//! Lightweight TypeScript/TSX transpiler for workspace layout scripts.
//!
//! Converts declarative TSX (`<Layout>`, `<Row>`, `<Col>`, `<Pane>`) and pure
//! TypeScript layout scripts into plain JavaScript evaluated inside a sandboxed
//! QuickJS runtime (`crate::layout_runtime`).

use std::collections::BTreeSet;

use crate::layout_jsx::parse_jsx_element;

#[path = "layout_tsx_generics.rs"]
mod generics;
#[path = "layout_tsx_scan.rs"]
mod scan;

use generics::{TypeStop, scan_ident_end, scan_number_end};
pub use scan::ZNIFF_LAYOUT_DTS;
use scan::{extract_import_specifier, is_expr_keyword};
pub(crate) use scan::{is_ident_continue, is_ident_start};

/// Maximum accepted layout script size (128 KiB).
pub const MAX_LAYOUT_SCRIPT_BYTES: usize = 128 * 1024;

/// Script category controlling allowed `import` modules and `export default` emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TsxScriptKind {
    Layout,
    Hook,
    Script,
}

/// Output of transpiling an ADR-0001 script (`<data_dir>/scripts/*.tsx|*.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CompiledScriptProgram {
    pub js: String,
    pub exported_names: BTreeSet<String>,
    pub has_default_export: bool,
}

/// Transpiles a user TSX/TS layout script into plain JavaScript assigning
/// `globalThis.__zniff_layout_export`.
pub fn transpile_layout_tsx(source: &str) -> Result<String, String> {
    if source.len() > MAX_LAYOUT_SCRIPT_BYTES {
        return Err(format!(
            "layout script exceeds size limit ({MAX_LAYOUT_SCRIPT_BYTES} bytes)"
        ));
    }
    if source.trim().is_empty() {
        return Err("layout script is empty".to_string());
    }
    let body = compile_tsx_program(source, TsxScriptKind::Layout)?;
    if !body.contains("__zniff_layout_export") {
        return Err("layout script must have an `export default` layout".to_string());
    }
    Ok(body)
}

pub(crate) fn compile_tsx_program(source: &str, kind: TsxScriptKind) -> Result<String, String> {
    TsxCompiler::new(source, kind).compile_program()
}

pub(crate) fn compile_script_program(source: &str) -> Result<CompiledScriptProgram, String> {
    let mut compiler = TsxCompiler::new(source, TsxScriptKind::Script);
    let js = compiler.compile_program()?;
    Ok(CompiledScriptProgram {
        js,
        exported_names: compiler.exported_names,
        has_default_export: compiler.has_default_export,
    })
}

#[inline(always)]
pub(crate) fn transpile_expr_into(source: &str, out: &mut String) -> Result<(), String> {
    TsxCompiler::new(source, TsxScriptKind::Hook)
        .compile_until(out, &[])
        .map(|_| ())
}

pub(crate) struct TsxCompiler<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) src: &'a str,
    pub(super) pos: usize,
    kind: TsxScriptKind,
    pub(super) expect_expr: bool,
    pub(super) stmt_boundary: bool,
    pub(super) after_dot: bool,
    pub(super) after_decl_keyword: bool,
    pub(super) decl_saw_binding: bool,
    pub(super) can_call_generic: bool,
    exported_names: BTreeSet<String>,
    has_default_export: bool,
}

impl<'a> TsxCompiler<'a> {
    fn new(source: &'a str, kind: TsxScriptKind) -> Self {
        Self {
            bytes: source.as_bytes(),
            src: source,
            pos: 0,
            kind,
            expect_expr: true,
            stmt_boundary: true,
            after_dot: false,
            after_decl_keyword: false,
            decl_saw_binding: false,
            can_call_generic: false,
            exported_names: BTreeSet::new(),
            has_default_export: false,
        }
    }

    #[inline(always)]
    fn finish_atom(&mut self, can_call_generic: bool) {
        self.expect_expr = false;
        self.stmt_boundary = false;
        self.after_dot = false;
        self.after_decl_keyword = false;
        self.can_call_generic = can_call_generic;
    }

    #[inline(always)]
    pub(crate) fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    #[inline(always)]
    pub(crate) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    #[inline(always)]
    pub(super) fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    #[inline(always)]
    pub(crate) fn advance(&mut self, count: usize) {
        self.pos += count;
    }

    #[inline(always)]
    pub(crate) fn starts_with(&self, pat: &str) -> bool {
        self.bytes[self.pos..].starts_with(pat.as_bytes())
    }

    #[inline(always)]
    pub(crate) fn skip_ws_and_comments(&mut self) -> Result<(), String> {
        self.scan_ws_and_comments(None)
    }

    #[inline(always)]
    fn copy_ws_and_comments(&mut self, out: &mut String) -> Result<(), String> {
        self.scan_ws_and_comments(Some(out))
    }

    fn scan_ws_and_comments(&mut self, mut out: Option<&mut String>) -> Result<(), String> {
        while !self.is_eof() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() {
                let start = self.pos;
                let mut saw_nl = false;
                while let Some(&ch) = self.bytes.get(self.pos) {
                    if !ch.is_ascii_whitespace() {
                        break;
                    }
                    saw_nl |= ch == b'\n';
                    self.pos += 1;
                }
                if saw_nl && !self.after_dot {
                    self.stmt_boundary = true;
                }
                if let Some(buf) = out.as_deref_mut() {
                    buf.push_str(&self.src[start..self.pos]);
                }
            } else if self.starts_with("//") {
                let start = self.pos;
                self.pos = match memchr::memchr(b'\n', &self.bytes[start..]) {
                    Some(off) => start + off,
                    None => self.bytes.len(),
                };
                if let Some(buf) = out.as_deref_mut() {
                    buf.push_str(&self.src[start..self.pos]);
                }
            } else if self.starts_with("/*") {
                let start = self.pos;
                let end = self.src[self.pos + 2..]
                    .find("*/")
                    .map(|idx| self.pos + 2 + idx + 2)
                    .ok_or_else(|| "unterminated block comment".to_string())?;
                self.pos = end;
                let slice = &self.src[start..self.pos];
                if !self.after_dot && memchr::memchr(b'\n', slice.as_bytes()).is_some() {
                    self.stmt_boundary = true;
                }
                if let Some(buf) = out.as_deref_mut() {
                    buf.push_str(slice);
                }
            } else {
                break;
            }
        }
        Ok(())
    }

    fn compile_program(&mut self) -> Result<String, String> {
        let mut out = String::with_capacity(self.src.len() + 64);
        self.compile_until(&mut out, &[])?;
        Ok(out)
    }

    pub(super) fn compile_until(
        &mut self,
        out: &mut String,
        stops: &[u8],
    ) -> Result<Option<u8>, String> {
        while !self.is_eof() {
            self.copy_ws_and_comments(out)?;
            let Some(b) = self.peek() else { break };
            if stops.contains(&b) {
                return Ok(Some(b));
            }
            if b == b'<' && self.expect_expr && self.looks_like_jsx_start() {
                parse_jsx_element(self, out)?;
                self.finish_atom(false);
            } else if b == b'<'
                && !self.expect_expr
                && self.can_call_generic
                && self.try_skip_call_generics()
            {
                self.stmt_boundary = false;
                self.after_dot = false;
                self.can_call_generic = false;
            } else if is_ident_start(b) {
                self.handle_identifier(out)?;
            } else if b == b'\'' || b == b'"' {
                self.copy_string(out)?;
                self.finish_atom(false);
            } else if b == b'`' {
                self.copy_template(out)?;
                self.finish_atom(false);
            } else if b == b'/' && self.expect_expr {
                self.copy_regex(out)?;
                self.finish_atom(false);
            } else if b == b'(' {
                self.handle_paren(out)?;
            } else if (b == b'{' || b == b'[') && self.after_decl_keyword && !self.decl_saw_binding
            {
                let close = if b == b'{' { b'}' } else { b']' };
                self.copy_balanced_destructure(out, close)?;
                self.decl_saw_binding = true;
                self.expect_expr = false;
                self.stmt_boundary = false;
                self.after_dot = false;
                self.can_call_generic = false;
            } else if b == b':' && self.after_decl_keyword {
                self.skip_type_until(TypeStop::Until(b"=,;\n"))?;
                if self.peek() == Some(b'=') {
                    out.push(' ');
                }
                self.after_decl_keyword = false;
                self.decl_saw_binding = false;
                self.stmt_boundary = false;
                self.after_dot = false;
                self.can_call_generic = false;
            } else if b.is_ascii_digit() {
                self.copy_number(out);
                self.finish_atom(false);
            } else {
                self.copy_operator_or_punct(out)?;
            }
        }
        Ok(None)
    }

    fn handle_identifier(&mut self, out: &mut String) -> Result<(), String> {
        let start = self.pos;
        let ident = self.read_ident();
        let expr_boundary = self.expect_expr;
        let was_after_dot = self.after_dot;
        let at_stmt_start = self.stmt_boundary && !was_after_dot;
        let next_same_line = self.next_same_line_byte();

        if at_stmt_start
            && ident == "import"
            && !matches!(next_same_line, Some(b':' | b'(' | b',' | b'}' | b'.'))
        {
            return self.handle_import(out);
        }
        if at_stmt_start
            && ident == "export"
            && !matches!(next_same_line, Some(b':' | b'(' | b',' | b'}' | b'.'))
        {
            return self.handle_export(out);
        }
        if at_stmt_start && ident == "interface" && self.same_line_word_like() {
            self.skip_interface_decl()?;
            self.expect_expr = true;
            self.stmt_boundary = true;
            self.after_dot = false;
            self.can_call_generic = false;
            return Ok(());
        }
        if at_stmt_start && ident == "type" && self.same_line_word_like() {
            self.skip_type_until(TypeStop::Until(b";"))?;
            if self.peek() == Some(b';') {
                self.pos += 1;
            }
            self.expect_expr = true;
            self.stmt_boundary = true;
            self.after_dot = false;
            self.can_call_generic = false;
            return Ok(());
        }
        if !expr_boundary && !was_after_dot && (ident == "as" || ident == "satisfies") {
            self.skip_type_until(TypeStop::Assertion)?;
            self.expect_expr = false;
            self.stmt_boundary = false;
            self.after_dot = false;
            self.can_call_generic = false;
            return Ok(());
        }

        self.stmt_boundary = false;
        self.after_dot = false;
        out.push_str(&self.src[start..self.pos]);
        if matches!(ident, "const" | "let" | "var") {
            self.after_decl_keyword = true;
            self.decl_saw_binding = false;
            self.expect_expr = true;
            self.can_call_generic = false;
            return Ok(());
        }
        if self.after_decl_keyword {
            if !self.decl_saw_binding && ident != "of" && ident != "in" {
                self.decl_saw_binding = true;
            } else {
                self.after_decl_keyword = false;
                self.decl_saw_binding = false;
            }
        }
        if ident == "function" && self.handle_function_header(out)? {
            return Ok(());
        }
        self.expect_expr = !was_after_dot && is_expr_keyword(ident);
        self.can_call_generic = !self.expect_expr;
        Ok(())
    }

    fn handle_function_header(&mut self, out: &mut String) -> Result<bool, String> {
        self.copy_ws_and_comments(out)?;
        if self.peek().is_some_and(is_ident_start) {
            let fn_name = self.read_ident().to_string();
            out.push_str(&fn_name);
        }
        self.copy_ws_and_comments(out)?;
        if self.peek() == Some(b'<') {
            self.skip_angle_generics()?;
            self.copy_ws_and_comments(out)?;
        }
        if self.peek() == Some(b'(') {
            self.copy_param_list_and_return_type(out, true)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn handle_paren(&mut self, out: &mut String) -> Result<(), String> {
        if self.expect_expr && self.looks_like_arrow_params() {
            return self.copy_param_list_and_return_type(out, false);
        }
        self.pos += 1;
        out.push('(');
        self.expect_expr = true;
        self.stmt_boundary = false;
        self.after_dot = false;
        self.can_call_generic = false;
        self.compile_until(out, b")")?;
        if self.peek() == Some(b')') {
            self.pos += 1;
            out.push(')');
        }
        self.expect_expr = false;
        self.stmt_boundary = false;
        self.after_dot = false;
        self.can_call_generic = true;
        Ok(())
    }

    fn copy_param_list_and_return_type(
        &mut self,
        out: &mut String,
        allow_brace_body: bool,
    ) -> Result<(), String> {
        if self.peek() != Some(b'(') {
            return Ok(());
        }
        self.pos += 1;
        out.push('(');
        self.expect_expr = true;
        loop {
            self.copy_ws_and_comments(out)?;
            match self.peek() {
                None => return Err("unterminated parameter list".to_string()),
                Some(b')') => {
                    self.pos += 1;
                    out.push(')');
                    break;
                }
                Some(b',') => {
                    self.pos += 1;
                    out.push(',');
                    self.expect_expr = true;
                }
                Some(b'?') => self.pos += 1,
                Some(b':') => self.skip_type_until(TypeStop::Until(b"=,)"))?,
                Some(b'=') => {
                    self.pos += 1;
                    out.push('=');
                    self.expect_expr = true;
                    self.compile_until(out, b",)")?;
                }
                Some(b'{') | Some(b'[') => {
                    let close = if self.peek() == Some(b'{') {
                        b'}'
                    } else {
                        b']'
                    };
                    self.copy_balanced_destructure(out, close)?;
                }
                Some(b'(') => self.handle_paren(out)?,
                Some(b) if is_ident_start(b) => {
                    let word = self.read_ident();
                    out.push_str(word);
                    self.expect_expr = false;
                }
                Some(_) => {
                    let ch = self.next_char();
                    out.push(ch);
                }
            }
        }
        self.copy_ws_and_comments(out)?;
        if self.peek() == Some(b':') {
            if allow_brace_body {
                self.skip_type_until(TypeStop::FnReturn)?;
            } else {
                self.skip_type_until(TypeStop::Arrow)?;
            }
        }
        self.copy_ws_and_comments(out)?;
        if self.starts_with("=>") {
            self.pos += 2;
            out.push_str("=>");
            self.expect_expr = true;
            self.stmt_boundary = false;
            self.after_dot = false;
            self.can_call_generic = false;
        } else {
            self.expect_expr = false;
            self.stmt_boundary = false;
            self.after_dot = false;
            self.can_call_generic = false;
        }
        Ok(())
    }

    fn copy_balanced_destructure(&mut self, out: &mut String, close: u8) -> Result<(), String> {
        let open = self.next_char();
        out.push(open);
        while !self.is_eof() {
            self.copy_ws_and_comments(out)?;
            match self.peek() {
                Some(b) if b == close => {
                    self.pos += 1;
                    out.push(close as char);
                    return Ok(());
                }
                Some(b'=') => {
                    self.pos += 1;
                    out.push('=');
                    self.expect_expr = true;
                    self.compile_until(out, &[b',', close])?;
                }
                Some(b'{') => self.copy_balanced_destructure(out, b'}')?,
                Some(b'[') => self.copy_balanced_destructure(out, b']')?,
                Some(b) if is_ident_start(b) => {
                    let word = self.read_ident();
                    out.push_str(word);
                }
                Some(_) => {
                    let ch = self.next_char();
                    out.push(ch);
                }
                None => break,
            }
        }
        Err("unterminated destructuring pattern".to_string())
    }

    fn handle_import(&mut self, out: &mut String) -> Result<(), String> {
        let stmt_start = self.pos;
        let (mut paren, mut brace) = (0usize, 0usize);
        while !self.is_eof() {
            self.skip_ws_and_comments()?;
            let Some(b) = self.peek() else { break };
            if matches!(b, b'\'' | b'"') {
                self.skip_string()?;
                continue;
            }
            if paren == 0 && brace == 0 && (b == b';' || b == b'\n') {
                if b == b';' {
                    self.pos += 1;
                }
                break;
            }
            match b {
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b'{' => brace += 1,
                b'}' => brace = brace.saturating_sub(1),
                _ => {}
            }
            self.next_char();
        }
        let stmt = self.src[stmt_start..self.pos].trim();
        let is_type_only = stmt.starts_with("type ") || stmt.starts_with("type{");
        if !is_type_only && let Some(spec) = extract_import_specifier(stmt) {
            let allowed = match self.kind {
                TsxScriptKind::Layout => spec == "zniff/layout",
                TsxScriptKind::Hook => spec == "zniff/hook",
                TsxScriptKind::Script => spec == "zniff/script",
            };
            if !allowed {
                let expected = match self.kind {
                    TsxScriptKind::Layout => "\"zniff/layout\"",
                    TsxScriptKind::Hook => "\"zniff/hook\"",
                    TsxScriptKind::Script => "\"zniff/script\"",
                };
                return Err(format!(
                    "unsupported import `{spec}`: only `{expected}` is available"
                ));
            }
        }
        for _ in 0..self.src[stmt_start..self.pos].matches('\n').count() {
            out.push('\n');
        }
        self.expect_expr = true;
        self.stmt_boundary = true;
        self.after_dot = false;
        self.can_call_generic = false;
        Ok(())
    }

    fn handle_export(&mut self, out: &mut String) -> Result<(), String> {
        self.copy_ws_and_comments(out)?;
        self.after_dot = false;
        match self.peek_ident() {
            Some("default") => {
                let _ = self.read_ident();
                self.has_default_export = true;
                let target = match self.kind {
                    TsxScriptKind::Layout => "globalThis.__zniff_layout_export =",
                    TsxScriptKind::Hook => "globalThis.__zniff_hook_default =",
                    TsxScriptKind::Script => "globalThis.__zniff_script_default =",
                };
                out.push_str(target);
                self.after_decl_keyword = false;
                self.decl_saw_binding = false;
                self.stmt_boundary = false;
            }
            Some("type") => {
                let _ = self.read_ident();
                self.skip_type_until(TypeStop::Until(b";"))?;
                if self.peek() == Some(b';') {
                    self.pos += 1;
                }
                self.stmt_boundary = true;
            }
            Some("interface") => {
                let _ = self.read_ident();
                self.skip_interface_decl()?;
                self.stmt_boundary = true;
            }
            None if self.peek() == Some(b'{') => {
                let inner = self.read_braced_inner()?;
                self.skip_ws_and_comments()?;
                if self.peek() == Some(b';') {
                    self.pos += 1;
                }
                if matches!(self.kind, TsxScriptKind::Hook | TsxScriptKind::Script) {
                    let slot = if self.kind == TsxScriptKind::Script {
                        "__zniff_script_exports"
                    } else {
                        "__zniff_hook_exports"
                    };
                    out.push_str(&format!("(globalThis.{slot} = globalThis.{slot} || {{}}"));
                    for part in inner.split(',') {
                        let clean = part.trim();
                        if clean.is_empty()
                            || clean.starts_with("type ")
                            || clean.starts_with("type{")
                        {
                            continue;
                        }
                        if let Some((local, alias)) = clean.split_once(" as ") {
                            let alias = alias.trim();
                            self.exported_names.insert(alias.to_string());
                            out.push_str(&format!(
                                ", globalThis.{slot}[{alias:?}] = {}",
                                local.trim()
                            ));
                        } else {
                            self.exported_names.insert(clean.to_string());
                            out.push_str(&format!(", globalThis.{slot}[{clean:?}] = {clean}"));
                        }
                    }
                    out.push_str(");");
                }
                self.stmt_boundary = true;
            }
            _ => {
                if self.kind == TsxScriptKind::Script
                    && let Some(name) = self.peek_exported_decl_name()
                {
                    self.exported_names.insert(name);
                }
                self.stmt_boundary = true;
            }
        }
        self.expect_expr = true;
        self.can_call_generic = false;
        Ok(())
    }
}

#[cfg(test)]
#[path = "layout_tsx_tests.rs"]
mod tests;
