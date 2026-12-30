//! Zero-dependency native incremental syntax highlighters registered via
//! `nsh_base::editor::register_highlighter` so `nsh-base` can omit `syntect` / `two-face` / `onig`.

mod specs;
#[cfg(test)]
mod tests;

use std::ops::Range;
use std::time::Duration;

use nsh_base::editor::{
    EditorHighlighter, EditorText, EditorTextEdit, EditorToken, EditorTokens, register_highlighter,
};
use nsh_core::time::Instant;

#[allow(unused_imports)]
use crate::prelude::*;

use self::specs::*;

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
        let mut lines_since_check = 0usize;
        let mut bytes_since_check = 0usize;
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
            lines_since_check += 1;
            bytes_since_check += len;
            if lines_since_check >= 64 || bytes_since_check >= 8192 {
                lines_since_check = 0;
                bytes_since_check = 0;
                if started.elapsed() >= budget {
                    break;
                }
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
        let mut line = std::mem::take(&mut self.scratch);
        let mut spans = std::mem::take(&mut self.spans);
        while line_idx <= last_line && off <= text.len() {
            line.clear();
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
        self.scratch = line;
        self.spans = spans;
        true
    }
}

const MAX_LINE_HIGHLIGHT_BYTES: usize = 16_384;

fn scan_line(
    spec: &LangSpec,
    line: &str,
    mode: LineMode,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> LineMode {
    let capped = if line.len() > MAX_LINE_HIGHLIGHT_BYTES {
        &line[..line.floor_char_boundary(MAX_LINE_HIGHLIGHT_BYTES)]
    } else {
        line
    };
    match spec.kind {
        LangKind::Markdown => {
            scan_markdown(capped, out);
            LineMode::Normal
        }
        LangKind::Diff => {
            scan_diff(capped, out);
            LineMode::Normal
        }
        LangKind::Markup => scan_markup(capped, mode, out),
        LangKind::Config => {
            scan_config(capped, out);
            LineMode::Normal
        }
        _ => scan_code(spec, capped, mode, out),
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

fn next_char_step(line: &str, i: usize) -> usize {
    if line.as_bytes()[i] < 0x80 {
        1
    } else {
        line[i..].chars().next().map_or(1, char::len_utf8)
    }
}

fn skip_escape(line: &str, i: usize) -> usize {
    i + 1 + line[i + 1..].chars().next().map_or(0, char::len_utf8)
}

fn advance_backtick_run(bytes: &[u8], mut j: usize) -> usize {
    while j < bytes.len() && bytes[j] == b'`' {
        j += 1;
    }
    j
}

fn is_md_underscore_boundary(ch: Option<char>) -> bool {
    ch.is_none_or(|c| !c.is_alphanumeric() && c != '_')
}

fn find_inline_code_end(bytes: &[u8], start: usize) -> Option<usize> {
    let ticks = advance_backtick_run(bytes, start) - start;
    if ticks == 0 {
        return None;
    }
    let mut j = start + ticks;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let end = advance_backtick_run(bytes, j);
            if end - j == ticks {
                return Some(end);
            }
            j = end;
            continue;
        }
        j += 1;
    }
    None
}

fn find_md_bracket_close(line: &str, mut i: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = skip_escape(line, i);
            continue;
        }
        if bytes[i] == b']' {
            return Some(i);
        }
        i += next_char_step(line, i);
    }
    None
}

fn find_md_delim_close(line: &str, open_end: usize, delim: u8, run: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut j = open_end;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = skip_escape(line, j);
            continue;
        }
        if bytes[j] == b'`' {
            j = find_inline_code_end(bytes, j).unwrap_or_else(|| advance_backtick_run(bytes, j));
            continue;
        }
        if bytes[j] == delim {
            let mut close_run = 0;
            while j + close_run < bytes.len() && bytes[j + close_run] == delim {
                close_run += 1;
            }
            let valid_prev = j > open_end
                && line[..j]
                    .chars()
                    .next_back()
                    .is_some_and(|c| !c.is_whitespace());
            let valid_after =
                delim != b'_' || is_md_underscore_boundary(line[j + close_run..].chars().next());
            if close_run == run && valid_prev && valid_after {
                return Some(j + close_run);
            }
            j += close_run;
            continue;
        }
        j += next_char_step(line, j);
    }
    None
}

fn push_md_emph_spans(
    line: &str,
    start: usize,
    open_end: usize,
    close_end: usize,
    tok: EditorToken,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) {
    let bytes = line.as_bytes();
    let close_start = close_end - (open_end - start);
    let mut seg_start = start;
    let mut j = open_end;
    while j < close_start {
        if bytes[j] == b'\\' {
            j = skip_escape(line, j);
            continue;
        }
        if bytes[j] == b'`'
            && let Some(code_end) = find_inline_code_end(bytes, j)
            && code_end <= close_start
        {
            if seg_start < j {
                out.push((seg_start..j, tok));
            }
            out.push((j..code_end, EditorToken::String));
            seg_start = code_end;
            j = code_end;
            continue;
        }
        j += next_char_step(line, j);
    }
    if seg_start < close_end {
        out.push((seg_start..close_end, tok));
    }
}

fn try_scan_md_emphasis(line: &str, i: usize, out: &mut Vec<(Range<usize>, EditorToken)>) -> usize {
    let bytes = line.as_bytes();
    let delim = bytes[i];
    let mut run = 0;
    while i + run < bytes.len() && bytes[i + run] == delim {
        run += 1;
    }
    if run > 3 {
        return i + run;
    }
    if delim == b'_' && !is_md_underscore_boundary(line[..i].chars().next_back()) {
        return i + run;
    }
    let Some(next_ch) = line[i + run..].chars().next() else {
        return i + run;
    };
    if next_ch.is_whitespace() {
        return i + run;
    }
    let Some(close_end) = find_md_delim_close(line, i + run, delim, run) else {
        return i + run;
    };
    let tok = if run >= 2 {
        EditorToken::Bold
    } else {
        EditorToken::Italic
    };
    push_md_emph_spans(line, i, i + run, close_end, tok, out);
    close_end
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
        if bytes[i] == b'\\' {
            i = skip_escape(line, i);
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(close) = find_inline_code_end(bytes, i) {
                out.push((i..close, EditorToken::String));
                i = close;
            } else {
                i = advance_backtick_run(bytes, i);
            }
            continue;
        }
        if bytes[i] == b'*' || bytes[i] == b'_' {
            i = try_scan_md_emphasis(line, i, out);
            continue;
        }
        if bytes[i] == b'['
            && let Some(rb) = find_md_bracket_close(line, i + 1)
        {
            out.push((i..rb + 1, EditorToken::Attr));
            i = rb + 1;
            continue;
        }
        i += next_char_step(line, i);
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
            let end = find_string_end(line, i + 1, b);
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
        i += next_char_step(line, i);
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
        i += next_char_step(line, i);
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
            let end = find_string_end(line, i + 1, bytes[i]);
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
        i += next_char_step(line, i);
    }
    bytes.len()
}

fn try_scan_jsx_tag(
    bytes: &[u8],
    i: usize,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> Option<usize> {
    if bytes[i] != b'<'
        || !bytes
            .get(i + 1)
            .is_some_and(|b| *b == b'/' || b.is_ascii_alphabetic())
    {
        return None;
    }
    let prev = bytes[..i]
        .iter()
        .rfind(|b| !b.is_ascii_whitespace())
        .copied();
    if !matches!(
        prev,
        None | Some(b'(' | b'=' | b'?' | b':' | b',' | b'[' | b'>')
    ) {
        return None;
    }
    let name_start = i + 1 + usize::from(bytes[i + 1] == b'/');
    let name_end = scan_tag_ident(bytes, name_start);
    if name_end <= name_start {
        return None;
    }
    let tok = if bytes[name_start].is_ascii_uppercase() {
        EditorToken::Title
    } else {
        EditorToken::Built
    };
    out.push((name_start..name_end, tok));
    Some(name_end)
}

fn scan_code_word(
    spec: &LangSpec,
    line: &str,
    i: usize,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> usize {
    let bytes = line.as_bytes();
    let end = scan_ident(bytes, i + usize::from(bytes[i] == b'@'));
    let word = &line[i..end];
    if spec.literals.binary_search(&word).is_ok() {
        out.push((i..end, EditorToken::Number));
    } else if spec.keywords.binary_search(&word).is_ok() {
        out.push((i..end, EditorToken::Keyword));
    } else if spec.builtins.binary_search(&word).is_ok() {
        out.push((i..end, EditorToken::Built));
    } else if spec.kind == LangKind::JsLike && bytes.get(end) == Some(&b'(') {
        out.push((i..end, EditorToken::Title));
    } else if spec.kind == LangKind::JsLike && followed_by_colon(bytes, end) {
        out.push((i..end, EditorToken::Attr));
    }
    end
}

fn match_operator_len(bytes: &[u8], i: usize) -> Option<usize> {
    const MULTI_CHAR_OPS: &[&[u8]] = &[
        b">>>=", b"===", b"!==", b">>>", b"<<=", b">>=", b"&&=", b"||=", b"??=", b"**=", b"//=",
        b"..=", b"...", b"=>", b"->", b"<-", b"|>", b"==", b"!=", b"<=", b">=", b"<>", b"&&",
        b"||", b"??", b"+=", b"-=", b"*=", b"/=", b"%=", b"&=", b"|=", b"^=", b":=", b"++", b"--",
        b"<<", b">>", b"**", b"//", b"..",
    ];
    let rest = &bytes[i..];
    if let Some(op) = MULTI_CHAR_OPS.iter().find(|op| rest.starts_with(op)) {
        return Some(op.len());
    }
    matches!(
        bytes[i],
        b'=' | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'<'
            | b'>'
            | b'!'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
    )
    .then_some(1)
}

fn scan_block_comment(
    line: &str,
    i: &mut usize,
    open_len: usize,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> Option<LineMode> {
    let Some(end) = line[*i + open_len..].find("*/") else {
        out.push((*i..line.len(), EditorToken::Comment));
        return Some(LineMode::BlockComment);
    };
    let stop = *i + open_len + end + 2;
    out.push((*i..stop, EditorToken::Comment));
    *i = stop;
    None
}

fn scan_code_string(
    spec: &LangSpec,
    line: &str,
    i: &mut usize,
    out: &mut Vec<(Range<usize>, EditorToken)>,
) -> Option<LineMode> {
    let bytes = line.as_bytes();
    let quote = bytes[*i];
    let (end, closed) = find_delim_end(line, *i + 1, quote);
    let mut tok = EditorToken::String;
    if spec.kind == LangKind::Json && quote == b'"' && followed_by_colon(bytes, end) {
        tok = EditorToken::Attr;
    }
    out.push((*i..end, tok));
    *i = end;
    (quote == b'`' && !closed).then_some(LineMode::TemplateString)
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
            if let Some(next_mode) = scan_block_comment(line, &mut i, 0, out) {
                return next_mode;
            }
            mode = LineMode::Normal;
            continue;
        }
        if mode == LineMode::TemplateString {
            let (end, closed) = find_delim_end(line, i, b'`');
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
            if let Some(next_mode) = scan_block_comment(line, &mut i, 2, out) {
                return next_mode;
            }
            continue;
        }
        if bytes[i] == b'"'
            || bytes[i] == b'\''
            || (spec.kind == LangKind::JsLike && bytes[i] == b'`')
        {
            if let Some(next_mode) = scan_code_string(spec, line, &mut i, out) {
                return next_mode;
            }
            continue;
        }
        if spec.kind == LangKind::JsLike
            && let Some(end) = try_scan_jsx_tag(bytes, i, out)
        {
            i = end;
            continue;
        }
        if (bytes[i].is_ascii_digit()
            || (bytes[i] == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
            && (i == 0 || !is_ident_cont(bytes[i - 1]))
        {
            let end = scan_number(bytes, i);
            out.push((i..end, EditorToken::Number));
            i = end;
            continue;
        }
        if is_ident_start(bytes[i]) || (bytes[i] == b'@' && spec.kind == LangKind::CStyle) {
            i = scan_code_word(spec, line, i, out);
            continue;
        }
        if spec.kind != LangKind::Json
            && let Some(op_len) = match_operator_len(bytes, i)
        {
            out.push((i..i + op_len, EditorToken::Operator));
            i += op_len;
            continue;
        }
        i += next_char_step(line, i);
    }
    mode
}

fn followed_by_colon(bytes: &[u8], mut i: usize) -> bool {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    bytes.get(i) == Some(&b':')
}

fn find_string_end(line: &str, start: usize, quote: u8) -> usize {
    find_delim_end(line, start, quote).0
}

fn find_delim_end(line: &str, mut i: usize, quote: u8) -> (usize, bool) {
    let bytes = line.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = skip_escape(line, i);
            continue;
        }
        if bytes[i] == quote {
            return (i + 1, true);
        }
        i += next_char_step(line, i);
    }
    (bytes.len(), false)
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    let mut i = start + usize::from(bytes[start] == b'-');
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_' | b'+' | b'-'))
    {
        if bytes[i] == b'.' && bytes.get(i + 1) == Some(&b'.') {
            break;
        }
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
pub fn ensure_highlighters_registered() {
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
