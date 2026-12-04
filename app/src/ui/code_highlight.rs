//! Zero-dependency native incremental syntax highlighters registered via
//! `nsh_base::editor::register_highlighter` so `nsh-base` can omit `syntect` / `two-face` / `onig`.

use std::ops::Range;
use std::time::Duration;

use nsh_base::editor::{
    EditorHighlighter, EditorText, EditorTextEdit, EditorToken, EditorTokens, register_highlighter,
};
use nsh_core::time::Instant;

#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LangKind {
    Json,
    JsLike,
    Markup,
    Config,
    HashCode,
    CStyle,
    Markdown,
    Diff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LineMode {
    #[default]
    Normal,
    BlockComment,
    HtmlComment,
    TemplateString,
}

#[derive(Clone, Copy, Default)]
struct LineMeta {
    start: LineMode,
    done: bool,
    len: usize,
}

#[derive(Clone, Copy)]
struct LangSpec {
    kind: LangKind,
    keywords: &'static [&'static str],
    builtins: &'static [&'static str],
    literals: &'static [&'static str],
    line_comment: &'static str,
    block_comments: bool,
}

const JSON_SPEC: LangSpec = LangSpec {
    kind: LangKind::Json,
    keywords: &[],
    builtins: &[],
    literals: &["true", "false", "null"],
    line_comment: "//",
    block_comments: true,
};

const JS_SPEC: LangSpec = LangSpec {
    kind: LangKind::JsLike,
    keywords: &[
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "of",
        "return",
        "static",
        "switch",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "yield",
    ],
    builtins: &[
        "Array",
        "Boolean",
        "Buffer",
        "Date",
        "Error",
        "JSON",
        "Map",
        "Math",
        "Number",
        "Object",
        "Promise",
        "RegExp",
        "Set",
        "String",
        "Symbol",
        "Uint8Array",
        "console",
        "zniff",
    ],
    literals: &[
        "true",
        "false",
        "null",
        "undefined",
        "NaN",
        "Infinity",
        "this",
    ],
    line_comment: "//",
    block_comments: true,
};

const MARKUP_SPEC: LangSpec = LangSpec {
    kind: LangKind::Markup,
    keywords: &[],
    builtins: &[],
    literals: &[],
    line_comment: "",
    block_comments: false,
};

const CONFIG_SPEC: LangSpec = LangSpec {
    kind: LangKind::Config,
    keywords: &[],
    builtins: &[],
    literals: &["true", "false", "null", "yes", "no", "on", "off"],
    line_comment: "#",
    block_comments: false,
};

const HASH_SPEC: LangSpec = LangSpec {
    kind: LangKind::HashCode,
    keywords: &[
        "and",
        "as",
        "async",
        "await",
        "break",
        "case",
        "class",
        "continue",
        "def",
        "default",
        "elif",
        "else",
        "enum",
        "except",
        "export",
        "extends",
        "finally",
        "for",
        "fragment",
        "from",
        "function",
        "global",
        "if",
        "implements",
        "import",
        "in",
        "input",
        "interface",
        "is",
        "lambda",
        "local",
        "mutation",
        "not",
        "on",
        "or",
        "pass",
        "query",
        "raise",
        "return",
        "scalar",
        "schema",
        "select",
        "subscription",
        "then",
        "try",
        "type",
        "union",
        "while",
        "with",
        "yield",
    ],
    builtins: &[
        "Boolean", "Float", "ID", "Int", "String", "dict", "echo", "exit", "int", "len", "list",
        "print", "range", "set", "str",
    ],
    literals: &["True", "False", "None", "true", "false", "null"],
    line_comment: "#",
    block_comments: false,
};

const C_SPEC: LangSpec = LangSpec {
    kind: LangKind::CStyle,
    keywords: &[
        "SELECT",
        "FROM",
        "WHERE",
        "INSERT",
        "INTO",
        "VALUES",
        "UPDATE",
        "SET",
        "DELETE",
        "JOIN",
        "LEFT",
        "RIGHT",
        "INNER",
        "ON",
        "GROUP",
        "ORDER",
        "BY",
        "LIMIT",
        "AS",
        "AND",
        "OR",
        "NOT",
        "NULL",
        "as",
        "async",
        "await",
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "crate",
        "default",
        "defer",
        "else",
        "enum",
        "fn",
        "for",
        "func",
        "go",
        "if",
        "impl",
        "import",
        "in",
        "interface",
        "let",
        "loop",
        "map",
        "match",
        "message",
        "mod",
        "mut",
        "option",
        "package",
        "pub",
        "range",
        "ref",
        "repeated",
        "return",
        "select",
        "self",
        "service",
        "struct",
        "switch",
        "syntax",
        "trait",
        "type",
        "unsafe",
        "use",
        "var",
        "where",
        "while",
        "@media",
        "@import",
        "@keyframes",
        "!important",
    ],
    builtins: &[
        "Arc", "Box", "Bytes", "Option", "Result", "Self", "String", "Vec", "bool", "bytes",
        "error", "f32", "f64", "i32", "i64", "int32", "int64", "px", "rem", "str", "string", "u32",
        "u64", "uint32", "uint64", "usize",
    ],
    literals: &[
        "true", "false", "null", "nil", "none", "Some", "None", "Ok", "Err",
    ],
    line_comment: "//",
    block_comments: true,
};

const MD_SPEC: LangSpec = LangSpec {
    kind: LangKind::Markdown,
    keywords: &[],
    builtins: &[],
    literals: &[],
    line_comment: "",
    block_comments: false,
};

const DIFF_SPEC: LangSpec = LangSpec {
    kind: LangKind::Diff,
    keywords: &[],
    builtins: &[],
    literals: &[],
    line_comment: "",
    block_comments: false,
};

struct NativeHighlighter {
    spec: LangSpec,
    lines: Vec<LineMeta>,
    parsed: usize,
    offset: usize,
    scratch: String,
    spans: Vec<(Range<usize>, EditorToken)>,
}

impl NativeHighlighter {
    fn new(spec: LangSpec) -> Self {
        Self {
            spec,
            lines: vec![LineMeta::default()],
            parsed: 0,
            offset: 0,
            scratch: String::new(),
            spans: Vec::new(),
        }
    }

    fn scan_line_into(&mut self, text: &str, mode: LineMode) -> LineMode {
        self.spans.clear();
        scan_line(&self.spec, text, mode, &mut self.spans)
    }
}

impl EditorHighlighter for NativeHighlighter {
    fn edited(&mut self, edit: &EditorTextEdit) {
        if edit.first_line >= self.lines.len() {
            return;
        }
        if self.parsed > edit.first_line {
            self.offset = self.lines[..edit.first_line].iter().map(|l| l.len).sum();
            self.parsed = edit.first_line;
        }
        let start = self.lines[edit.first_line].start;
        let remove_end = (edit.first_line + edit.old_line_count).min(self.lines.len());
        self.lines.splice(
            edit.first_line..remove_end,
            std::iter::repeat_n(LineMeta::default(), edit.new_line_count),
        );
        if self.lines.is_empty() || edit.first_line == self.lines.len() {
            self.lines.push(LineMeta::default());
        }
        self.lines[edit.first_line].start = start;
        self.lines[edit.first_line].done = false;
    }

    fn highlight(
        &mut self,
        text: &EditorText,
        last_line: usize,
        budget: Duration,
        tokens: &mut EditorTokens,
    ) -> bool {
        let started = Instant::now();
        while self.parsed < self.lines.len() && self.parsed <= last_line {
            if self.offset > text.len() {
                self.lines.truncate(self.parsed.max(1));
                self.parsed = self.parsed.min(self.lines.len() - 1);
                break;
            }
            let index = self.parsed;
            let mut raw = std::mem::take(&mut self.scratch);
            let newline = text.read_line(self.offset, &mut raw);
            let len = raw.len();
            let content = raw.trim_end_matches(['\r', '\n']);
            let mode = self.lines[index].start;
            let next_mode = self.scan_line_into(content, mode);
            self.scratch = raw;
            tokens.line(index, self.spans.drain(..));

            let line = &mut self.lines[index];
            line.done = true;
            line.len = len;
            self.parsed = index + 1;
            self.offset += len;
            if !newline {
                self.lines.truncate(index + 1);
                break;
            }
            let next = index + 1;
            if next == self.lines.len() {
                self.lines.push(LineMeta::default());
            }
            if self.lines[next].done && self.lines[next].start == next_mode {
                while self.lines.get(self.parsed).is_some_and(|l| l.done) {
                    self.offset += self.lines[self.parsed].len;
                    self.parsed += 1;
                }
            } else {
                self.lines[next].start = next_mode;
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        self.parsed > last_line || self.parsed >= self.lines.len()
    }

    fn frontier(&self) -> usize {
        self.parsed
    }

    fn guess(
        &mut self,
        text: &EditorText,
        first_line: usize,
        offset: usize,
        last_line: usize,
        tokens: &mut EditorTokens,
    ) -> bool {
        let mut off = offset;
        let mut line_idx = first_line;
        let mut mode = LineMode::Normal;
        let mut line = String::new();
        let mut spans = Vec::new();
        while line_idx <= last_line && off <= text.len() {
            let newline = text.read_line(off, &mut line);
            let len = line.len();
            let content = line.trim_end_matches(['\r', '\n']);
            spans.clear();
            mode = scan_line(&self.spec, content, mode, &mut spans);
            tokens.line(line_idx, spans.drain(..));
            off += len;
            line_idx += 1;
            if !newline || len == 0 {
                break;
            }
        }
        true
    }
}

fn scan_line(
    spec: &LangSpec,
    line: &str,
    mode: LineMode,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> LineMode {
    match spec.kind {
        LangKind::Markdown => {
            scan_markdown(line, out);
            LineMode::Normal
        }
        LangKind::Diff => {
            scan_diff(line, out);
            LineMode::Normal
        }
        LangKind::Markup => scan_markup(line, mode, out),
        LangKind::Config => {
            scan_config(line, out);
            LineMode::Normal
        }
        _ => scan_code(spec, line, mode, out),
    }
}

fn scan_diff(line: &str, out: &mut Vec<(Range<usize>, EditorToken)>) {
    let tok = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
        Some(EditorToken::Keyword)
    } else if line.starts_with('+') {
        Some(EditorToken::String)
    } else if line.starts_with('-') {
        Some(EditorToken::Deletion)
    } else {
        None
    };
    if let Some(tok) = tok
        && !line.is_empty()
    {
        out.push((0..line.len(), tok));
    }
}

fn scan_markdown(line: &str, out: &mut Vec<(Range<usize>, EditorToken)>) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("```") {
        let start = line.len() - trimmed.len();
        out.push((
            start..line.len(),
            if trimmed.starts_with('#') {
                EditorToken::Keyword
            } else {
                EditorToken::String
            },
        ));
        return;
    }
    if trimmed.starts_with('>') {
        out.push((0..line.len(), EditorToken::Comment));
        return;
    }
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`'
            && let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'`')
        {
            let close = i + 1 + end + 1;
            out.push((i..close, EditorToken::String));
            i = close;
            continue;
        }
        if bytes[i] == b'['
            && let Some(rb) = bytes[i + 1..].iter().position(|&b| b == b']')
        {
            let rb_abs = i + 1 + rb;
            out.push((i..rb_abs + 1, EditorToken::Attr));
            i = rb_abs + 1;
            continue;
        }
        i += 1;
    }
}

fn scan_config(line: &str, out: &mut Vec<(Range<usize>, EditorToken)>) {
    let bytes = line.as_bytes();
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.starts_with('#') || trimmed.starts_with(';') {
        out.push((indent..line.len(), EditorToken::Comment));
        return;
    }
    if trimmed.starts_with('[')
        && let Some(end) = trimmed.find(']')
    {
        out.push((indent..indent + end + 1, EditorToken::Title));
        return;
    }
    let mut i = indent;
    if trimmed.starts_with("- ") {
        i += 2;
    }
    if let Some(sep_rel) = bytes[i..].iter().position(|&b| b == b'=' || b == b':') {
        let sep = i + sep_rel;
        let next_is_space = bytes[sep] == b'=' || bytes.get(sep + 1).is_none_or(|b| *b == b' ');
        let key_end = line[i..sep].trim_end().len() + i;
        if next_is_space && key_end > i {
            out.push((i..key_end, EditorToken::Attr));
            scan_value_tail(line, sep + 1, out);
            return;
        }
    }
    scan_value_tail(line, indent, out);
}

fn scan_value_tail(line: &str, mut i: usize, out: &mut Vec<(Range<usize>, EditorToken)>) {
    let bytes = line.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'#' {
            out.push((i..bytes.len(), EditorToken::Comment));
            return;
        }
        if b == b'"' || b == b'\'' {
            let end = find_string_end(bytes, i + 1, b);
            out.push((i..end, EditorToken::String));
            i = end;
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let end = scan_number(bytes, i);
            out.push((i..end, EditorToken::Number));
            i = end;
            continue;
        }
        if is_ident_start(b) {
            let end = scan_ident(bytes, i);
            if matches!(&line[i..end], "true" | "false" | "null" | "yes" | "no") {
                out.push((i..end, EditorToken::Number));
            }
            i = end;
            continue;
        }
        i += 1;
    }
}

fn scan_markup(
    line: &str,
    mut mode: LineMode,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> LineMode {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if mode == LineMode::HtmlComment {
            if let Some(end) = line[i..].find("-->") {
                let stop = i + end + 3;
                out.push((i..stop, EditorToken::Comment));
                i = stop;
                mode = LineMode::Normal;
                continue;
            }
            out.push((i..bytes.len(), EditorToken::Comment));
            return LineMode::HtmlComment;
        }
        if bytes[i..].starts_with(b"<!--") {
            if let Some(end) = line[i + 4..].find("-->") {
                let stop = i + 4 + end + 3;
                out.push((i..stop, EditorToken::Comment));
                i = stop;
            } else {
                out.push((i..bytes.len(), EditorToken::Comment));
                return LineMode::HtmlComment;
            }
            continue;
        }
        if bytes[i] == b'<' {
            i = scan_tag(line, i, out);
            continue;
        }
        i += 1;
    }
    mode
}

fn scan_tag(line: &str, start: usize, out: &mut Vec<(Range<usize>, EditorToken)>) -> usize {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    if bytes.get(i) == Some(&b'/') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'!') || bytes.get(i) == Some(&b'?') {
        let close = bytes[i..]
            .iter()
            .position(|&b| b == b'>')
            .map_or(bytes.len(), |p| i + p + 1);
        out.push((start..close, EditorToken::Keyword));
        return close;
    }
    if i < bytes.len() && is_ident_start(bytes[i]) {
        let name_end = scan_tag_ident(bytes, i);
        out.push((i..name_end, EditorToken::Built));
        i = name_end;
    }
    while i < bytes.len() {
        if bytes[i] == b'>' {
            return i + 1;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = find_string_end(bytes, i + 1, bytes[i]);
            out.push((i..end, EditorToken::String));
            i = end;
            continue;
        }
        if is_ident_start(bytes[i]) {
            let end = scan_tag_ident(bytes, i);
            let mut ws = end;
            while ws < bytes.len() && bytes[ws].is_ascii_whitespace() {
                ws += 1;
            }
            if bytes.get(ws) == Some(&b'=') {
                out.push((i..end, EditorToken::Attr));
            }
            i = end;
            continue;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_code(
    spec: &LangSpec,
    line: &str,
    mut mode: LineMode,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> LineMode {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if mode == LineMode::BlockComment {
            if let Some(end) = line[i..].find("*/") {
                let stop = i + end + 2;
                out.push((i..stop, EditorToken::Comment));
                i = stop;
                mode = LineMode::Normal;
                continue;
            }
            out.push((i..bytes.len(), EditorToken::Comment));
            return LineMode::BlockComment;
        }
        if mode == LineMode::TemplateString {
            let (end, closed) = find_delim_end(bytes, i, b'`');
            out.push((i..end, EditorToken::String));
            if !closed {
                return LineMode::TemplateString;
            }
            i = end;
            mode = LineMode::Normal;
            continue;
        }
        if !spec.line_comment.is_empty() && bytes[i..].starts_with(spec.line_comment.as_bytes()) {
            out.push((i..bytes.len(), EditorToken::Comment));
            return LineMode::Normal;
        }
        if spec.block_comments && bytes[i..].starts_with(b"/*") {
            if let Some(end) = line[i + 2..].find("*/") {
                let stop = i + 2 + end + 2;
                out.push((i..stop, EditorToken::Comment));
                i = stop;
            } else {
                out.push((i..bytes.len(), EditorToken::Comment));
                return LineMode::BlockComment;
            }
            continue;
        }
        if bytes[i] == b'"'
            || bytes[i] == b'\''
            || (spec.kind == LangKind::JsLike && bytes[i] == b'`')
        {
            let quote = bytes[i];
            let (end, closed) = find_delim_end(bytes, i + 1, quote);
            let mut tok = EditorToken::String;
            if spec.kind == LangKind::Json && quote == b'"' && followed_by_colon(bytes, end) {
                tok = EditorToken::Attr;
            }
            out.push((i..end, tok));
            if quote == b'`' && !closed {
                return LineMode::TemplateString;
            }
            i = end;
            continue;
        }
        if spec.kind == LangKind::JsLike
            && bytes[i] == b'<'
            && bytes
                .get(i + 1)
                .is_some_and(|b| *b == b'/' || b.is_ascii_alphabetic())
        {
            let prev = bytes[..i]
                .iter()
                .rfind(|b| !b.is_ascii_whitespace())
                .copied();
            if matches!(
                prev,
                None | Some(b'(' | b'=' | b'?' | b':' | b',' | b'[' | b'>')
            ) {
                let name_start = i + usize::from(bytes[i + 1] == b'/');
                let name_end = scan_tag_ident(bytes, name_start);
                if name_end > name_start {
                    let tok = if bytes[name_start].is_ascii_uppercase() {
                        EditorToken::Title
                    } else {
                        EditorToken::Built
                    };
                    out.push((name_start..name_end, tok));
                    i = name_end;
                    continue;
                }
            }
        }
        if bytes[i].is_ascii_digit()
            || (bytes[i] == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let prev_ident = i > 0 && is_ident_cont(bytes[i - 1]);
            if !prev_ident {
                let end = scan_number(bytes, i);
                out.push((i..end, EditorToken::Number));
                i = end;
                continue;
            }
        }
        if is_ident_start(bytes[i]) || (bytes[i] == b'@' && spec.kind == LangKind::CStyle) {
            let end = scan_ident(bytes, i + usize::from(bytes[i] == b'@'));
            let word = &line[i..end];
            if spec.literals.contains(&word) {
                out.push((i..end, EditorToken::Number));
            } else if spec.keywords.contains(&word) {
                out.push((i..end, EditorToken::Keyword));
            } else if spec.builtins.contains(&word) {
                out.push((i..end, EditorToken::Built));
            } else if spec.kind == LangKind::JsLike && bytes.get(end) == Some(&b'(') {
                out.push((i..end, EditorToken::Title));
            } else if spec.kind == LangKind::JsLike && followed_by_colon(bytes, end) {
                out.push((i..end, EditorToken::Attr));
            }
            i = end;
            continue;
        }
        i += 1;
    }
    mode
}

fn followed_by_colon(bytes: &[u8], mut i: usize) -> bool {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    bytes.get(i) == Some(&b':')
}

fn find_string_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    find_delim_end(bytes, start, quote).0
}

fn find_delim_end(bytes: &[u8], mut i: usize, quote: u8) -> (usize, bool) {
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return (i + 1, true);
        }
        i += 1;
    }
    (bytes.len(), false)
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    let mut i = start + usize::from(bytes[start] == b'-');
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'+' | b'-'))
    {
        if matches!(bytes[i], b'+' | b'-')
            && !bytes.get(i - 1).is_some_and(|b| matches!(*b, b'e' | b'E'))
        {
            break;
        }
        i += 1;
    }
    i
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || matches!(b, b'_' | b'$')
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$')
}

fn scan_ident(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && is_ident_cont(bytes[i]) {
        i += 1;
    }
    i
}

fn scan_tag_ident(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && (is_ident_cont(bytes[i]) || matches!(bytes[i], b'-' | b':' | b'.')) {
        i += 1;
    }
    i
}

#[derive(Clone, Default)]
struct HighlightersReady(Rc<Cell<bool>>);

const REGISTERED_HIGHLIGHTERS: &[(&str, LangSpec)] = &[
    ("JSON", JSON_SPEC),
    ("TSX", JS_SPEC),
    ("TypeScript", JS_SPEC),
    ("JavaScript", JS_SPEC),
    ("JSX", JS_SPEC),
    ("HTML", MARKUP_SPEC),
    ("XML", MARKUP_SPEC),
    ("TOML", CONFIG_SPEC),
    ("YAML", CONFIG_SPEC),
    ("INI", CONFIG_SPEC),
    ("Markdown", MD_SPEC),
    ("GraphQL", HASH_SPEC),
    ("Shell", HASH_SPEC),
    ("Python", HASH_SPEC),
    ("CSS", C_SPEC),
    ("SQL", C_SPEC),
    ("Rust", C_SPEC),
    ("Go", C_SPEC),
    ("Protocol Buffers", C_SPEC),
    ("Diff", DIFF_SPEC),
];

/// Registers zero-dependency native highlighters once per reactive engine surface.
pub(crate) fn ensure_highlighters_registered() {
    let Some(flag) = nsh_core::prelude::try_global::<HighlightersReady>() else {
        return;
    };
    let already = flag.with_untracked(|state| {
        if state.0.get() {
            true
        } else {
            state.0.set(true);
            false
        }
    });
    if already {
        return;
    }
    for &(language, spec) in REGISTERED_HIGHLIGHTERS {
        register_highlighter(language, move || Box::new(NativeHighlighter::new(spec)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_tokens(
        spec: LangSpec,
        line: &str,
        mode: LineMode,
    ) -> (Vec<(Range<usize>, EditorToken)>, LineMode) {
        let mut out = Vec::new();
        let next = scan_line(&spec, line, mode, &mut out);
        (out, next)
    }

    #[test]
    fn highlights_json_keys_values_and_literals() {
        let line = r#"  "host": "api.vicanso.dev", "ok": true, "ms": 42"#;
        let (toks, next) = scan_tokens(JSON_SPEC, line, LineMode::Normal);
        assert_eq!(next, LineMode::Normal);
        assert!(
            toks.iter()
                .any(|(r, t)| &line[r.clone()] == "\"host\"" && *t == EditorToken::Attr)
        );
        assert!(
            toks.iter().any(
                |(r, t)| &line[r.clone()] == "\"api.vicanso.dev\"" && *t == EditorToken::String
            )
        );
        assert!(
            toks.iter()
                .any(|(r, t)| &line[r.clone()] == "true" && *t == EditorToken::Number)
        );
        assert!(
            toks.iter()
                .any(|(r, t)| &line[r.clone()] == "42" && *t == EditorToken::Number)
        );
    }

    #[test]
    fn highlights_tsx_html_toml_diff_and_multiline_state() {
        // Multiline block comment state carries across lines and converges back to Normal.
        let mut mode = LineMode::Normal;
        let mut spans = Vec::new();
        mode = scan_line(&JS_SPEC, "/* open", mode, &mut spans);
        assert_eq!(mode, LineMode::BlockComment);
        assert_eq!(spans, vec![(0..7, EditorToken::Comment)]);

        spans.clear();
        mode = scan_line(
            &JS_SPEC,
            "still comment */ export const x = 1;",
            mode,
            &mut spans,
        );
        assert_eq!(mode, LineMode::Normal);
        assert!(
            spans
                .iter()
                .any(|(r, t)| r == &(0..16) && *t == EditorToken::Comment)
        );
        assert!(spans.iter().any(|(_, t)| *t == EditorToken::Keyword));
        assert!(spans.iter().any(|(_, t)| *t == EditorToken::Number));

        // HTML multiline comment + tag/attr/string.
        spans.clear();
        mode = scan_line(&MARKUP_SPEC, "<!-- hidden", LineMode::Normal, &mut spans);
        assert_eq!(mode, LineMode::HtmlComment);
        spans.clear();
        mode = scan_line(
            &MARKUP_SPEC,
            "end --><div id=\"app\">hi</div>",
            mode,
            &mut spans,
        );
        assert_eq!(mode, LineMode::Normal);
        assert!(spans.iter().any(|(_, t)| *t == EditorToken::Built));
        assert!(spans.iter().any(|(_, t)| *t == EditorToken::Attr));
        assert!(spans.iter().any(|(_, t)| *t == EditorToken::String));

        // TOML & Diff.
        let (toml_toks, _) = scan_tokens(CONFIG_SPEC, "port = 8877 # proxy", LineMode::Normal);
        assert!(toml_toks.iter().any(|(_, t)| *t == EditorToken::Attr));
        assert!(toml_toks.iter().any(|(_, t)| *t == EditorToken::Number));
        assert!(toml_toks.iter().any(|(_, t)| *t == EditorToken::Comment));

        let (diff_toks, _) = scan_tokens(DIFF_SPEC, "+added line", LineMode::Normal);
        assert_eq!(diff_toks, vec![(0..11, EditorToken::String)]);
        let (del_toks, _) = scan_tokens(DIFF_SPEC, "-removed line", LineMode::Normal);
        assert_eq!(del_toks, vec![(0..13, EditorToken::Deletion)]);
    }

    #[test]
    fn native_highlighter_edited_resets_frontier() {
        let mut hl = NativeHighlighter::new(JS_SPEC);
        hl.lines = vec![
            LineMeta {
                start: LineMode::Normal,
                done: true,
                len: 5,
            },
            LineMeta {
                start: LineMode::BlockComment,
                done: true,
                len: 6,
            },
            LineMeta {
                start: LineMode::Normal,
                done: true,
                len: 4,
            },
        ];
        hl.parsed = 3;
        hl.offset = 15;
        hl.edited(&EditorTextEdit::lines(1, 1, 2));
        assert_eq!(hl.frontier(), 1);
        assert_eq!(hl.offset, 5);
        assert_eq!(hl.lines.len(), 4);
        assert_eq!(hl.lines[1].start, LineMode::BlockComment);
        assert!(!hl.lines[1].done);
    }
}
