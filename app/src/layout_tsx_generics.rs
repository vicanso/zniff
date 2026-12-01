//! Type-annotation, `as`/`satisfies` assertion, and call-site generic argument
//! scanners for [`crate::layout_tsx::TsxCompiler`].

use super::{TsxCompiler, is_ident_continue, is_ident_start};

pub(super) enum TypeStop<'a> {
    Until(&'a [u8]),
    Arrow,
    FnReturn,
    Assertion,
}

enum TypeStep {
    Stop,
    Consumed,
    Fallthrough,
}

impl<'a> TsxCompiler<'a> {
    pub(super) fn skip_type_until(&mut self, stop: TypeStop<'_>) -> Result<(), String> {
        if !matches!(stop, TypeStop::Assertion) && self.peek() == Some(b':') {
            self.pos += 1;
        }
        let (mut angle, mut brace, mut paren, mut bracket) = (0usize, 0usize, 0usize, 0usize);
        let (mut last_ident, mut saw_any, mut allow_minus) = (None, false, true);
        let mut expecting_type = true;
        while !self.is_eof() {
            let b = self.bytes[self.pos];
            let flat = angle == 0 && brace == 0 && paren == 0 && bracket == 0;
            if matches!(b, b'\'' | b'"' | b'`') || self.starts_with("/*") || self.starts_with("//")
            {
                if self.skip_type_trivia(b, flat, matches!(stop, TypeStop::Assertion))? {
                    return Ok(());
                }
                if flat && matches!(b, b'\'' | b'"' | b'`') {
                    (last_ident, saw_any, allow_minus) = (None, true, false);
                    expecting_type = false;
                }
                continue;
            }
            if flat {
                let step = match stop {
                    TypeStop::Arrow if self.starts_with("=>") => TypeStep::Stop,
                    TypeStop::Until(terms) if terms.contains(&b) => {
                        if b == b'=' && self.starts_with("=>") {
                            self.pos += 2;
                            TypeStep::Consumed
                        } else {
                            TypeStep::Stop
                        }
                    }
                    TypeStop::FnReturn => self.step_fn_return_flat(b, &mut expecting_type),
                    TypeStop::Assertion => {
                        self.step_assertion_flat(b, &mut last_ident, &mut saw_any, &mut allow_minus)
                    }
                    _ => TypeStep::Fallthrough,
                };
                match step {
                    TypeStep::Stop => return Ok(()),
                    TypeStep::Consumed => continue,
                    TypeStep::Fallthrough => {}
                }
            }
            match b {
                b'<' => angle += 1,
                b'>' if self.pos > 0 && self.bytes[self.pos - 1] != b'=' => {
                    angle = angle.saturating_sub(1);
                }
                b'{' => brace += 1,
                b'}' => brace = brace.saturating_sub(1),
                b'(' => paren += 1,
                b')' => paren = paren.saturating_sub(1),
                b'[' => bracket += 1,
                b']' => bracket = bracket.saturating_sub(1),
                _ => {}
            }
            if angle == 0 && brace == 0 && paren == 0 && bracket == 0 {
                (last_ident, saw_any) = (None, true);
                allow_minus = matches!(b, b'|' | b'&');
                expecting_type = false;
            }
            self.next_char();
        }
        if matches!(stop, TypeStop::Arrow) {
            Err("expected `=>` after arrow return type".to_string())
        } else {
            Ok(())
        }
    }

    fn step_fn_return_flat(&mut self, b: u8, expecting_type: &mut bool) -> TypeStep {
        if b.is_ascii_whitespace() {
            self.pos += 1;
            return TypeStep::Consumed;
        }
        if b == b'=' {
            if self.starts_with("=>") {
                self.pos += 2;
                *expecting_type = true;
                return TypeStep::Consumed;
            }
            return TypeStep::Stop;
        }
        if b == b';' {
            return TypeStep::Stop;
        }
        if b == b'{' {
            return if *expecting_type {
                TypeStep::Fallthrough
            } else {
                TypeStep::Stop
            };
        }
        if matches!(b, b'|' | b'&' | b'?' | b':' | b'.' | b'-') {
            self.pos += 1;
            *expecting_type = true;
            return TypeStep::Consumed;
        }
        if is_ident_start(b) {
            let ident = self.read_ident();
            *expecting_type = TYPE_PREFIX_KW.contains(&ident) || matches!(ident, "extends" | "is");
            return TypeStep::Consumed;
        }
        TypeStep::Fallthrough
    }

    pub(super) fn skip_type_trivia(
        &mut self,
        b: u8,
        flat: bool,
        stop_on_comment_nl: bool,
    ) -> Result<bool, String> {
        if matches!(b, b'\'' | b'"') {
            self.skip_string()?;
        } else if b == b'`' {
            self.pos = skip_template_bytes(self.src, self.pos)
                .ok_or_else(|| "unterminated template literal".to_string())?;
        } else if self.starts_with("/*") {
            let end = self.src[self.pos + 2..]
                .find("*/")
                .map(|idx| self.pos + 4 + idx)
                .ok_or_else(|| "unterminated block comment".to_string())?;
            if stop_on_comment_nl && flat && self.src[self.pos..end].contains('\n') {
                return Ok(true);
            }
            self.pos = end;
        } else if self.starts_with("//") {
            if stop_on_comment_nl && flat {
                return Ok(true);
            }
            while !self.is_eof() && self.bytes[self.pos] != b'\n' {
                self.pos += 1;
            }
        }
        Ok(false)
    }

    fn step_assertion_flat(
        &mut self,
        b: u8,
        last_ident: &mut Option<&'a str>,
        saw_any: &mut bool,
        allow_minus: &mut bool,
    ) -> TypeStep {
        if self.starts_with("=>") {
            self.pos += 2;
            (*last_ident, *saw_any, *allow_minus) = (None, true, true);
            return TypeStep::Consumed;
        }
        if b == b'<' {
            if self.try_skip_assertion_generics(*last_ident, *saw_any) {
                (*last_ident, *saw_any, *allow_minus) = (None, true, false);
                return TypeStep::Consumed;
            }
            return TypeStep::Stop;
        }
        if b == b'-' && *allow_minus && self.peek_at(1).is_some_and(|n| n.is_ascii_digit()) {
            self.pos += 1;
            (*last_ident, *saw_any, *allow_minus) = (None, true, false);
            return TypeStep::Consumed;
        }
        if self.is_assertion_terminator(b) {
            return TypeStep::Stop;
        }
        if is_ident_start(b) {
            if *saw_any && matches!(self.peek_ident(), Some("instanceof" | "in")) {
                return TypeStep::Stop;
            }
            *last_ident = Some(self.read_ident());
            (*saw_any, *allow_minus) = (true, false);
            return TypeStep::Consumed;
        }
        if matches!(b, b' ' | b'\t' | b'\r') {
            self.pos += 1;
            return TypeStep::Consumed;
        }
        TypeStep::Fallthrough
    }

    fn is_assertion_terminator(&self, b: u8) -> bool {
        match b {
            b',' | b';' | b')' | b']' | b'}' | b'?' | b':' | b'+' | b'-' | b'*' | b'/' | b'%'
            | b'^' | b'!' | b'>' | b'=' | b'\n' => true,
            b'&' => self.starts_with("&&") || self.starts_with("&="),
            b'|' => self.starts_with("||") || self.starts_with("|="),
            _ => false,
        }
    }

    fn try_skip_assertion_generics(&mut self, last_ident: Option<&str>, saw_any: bool) -> bool {
        let allowed = last_ident.map_or(!saw_any, |w| !PRIM_TYPE_KW.contains(&w));
        let Some(end) = allowed
            .then(|| self.scan_generic_type_args(self.pos))
            .flatten()
        else {
            return false;
        };
        let Some(next) = self.skip_ws_and_comments_from(end, true) else {
            return false;
        };
        let ok = match self.bytes.get(next).copied() {
            None => saw_any,
            Some(b) if !saw_any => b == b'(',
            Some(b) if b",;)]}?:+-*/%^!<>=&|[\n".contains(&b) => true,
            Some(b) if is_ident_start(b) => matches!(
                &self.src[next..scan_ident_end(self.bytes, next)],
                "as" | "satisfies" | "instanceof" | "in"
            ),
            _ => false,
        };
        if ok {
            self.pos = end;
        }
        ok
    }

    pub(super) fn try_skip_call_generics(&mut self) -> bool {
        let Some(end) = self.scan_generic_type_args(self.pos) else {
            return false;
        };
        let Some(next) = self.skip_ws_and_comments_from(end, false) else {
            return false;
        };
        if matches!(self.bytes.get(next), Some(b'(' | b'`')) {
            self.pos = end;
            return true;
        }
        false
    }

    fn scan_generic_type_args(&self, start: usize) -> Option<usize> {
        if self.bytes.get(start) != Some(&b'<')
            || self.src[start..].starts_with("<=")
            || self.src[start..].starts_with("<<")
        {
            return None;
        }
        let mut idx = start + 1;
        let mut st = GenericScan {
            angle: 1,
            expecting_type: true,
            ..Default::default()
        };
        while idx < self.bytes.len() {
            idx = self.skip_ws_and_comments_from(idx, false)?;
            let b = *self.bytes.get(idx)?;
            if matches!(b, b'\'' | b'"' | b'`') {
                st.consume_atom()?;
                idx = if b == b'`' {
                    skip_template_bytes(self.src, idx)?
                } else {
                    skip_quoted_checked(self.src, idx)?
                };
            } else if b == b'=' && self.src[idx..].starts_with("=>") {
                idx += 2;
                st.consume_op();
            } else if is_ident_start(b) {
                let end = scan_ident_end(self.bytes, idx);
                st.consume_ident(&self.src[idx..end])?;
                idx = end;
            } else if b.is_ascii_digit() {
                st.consume_atom()?;
                idx = scan_number_end(self.bytes, idx);
            } else if let Some(done) = self.step_generic_punct(b, &mut idx, &mut st)? {
                return Some(done);
            }
        }
        None
    }

    fn step_generic_punct(
        &self,
        b: u8,
        idx: &mut usize,
        st: &mut GenericScan,
    ) -> Option<Option<usize>> {
        let rest = &self.src[*idx..];
        let next = self.bytes.get(*idx + 1).copied();
        match b {
            b'<' if next != Some(b'=') => {
                st.angle += 1;
                *idx += 1;
                st.consume_op();
            }
            b'>' if next != Some(b'=') => return st.close_angle(idx),
            b'{' | b'(' | b'[' => st.open_delim(b, idx)?,
            b'}' | b')' | b']' => st.close_delim(b, idx)?,
            b',' => {
                if st.flat() && st.expecting_type {
                    return None;
                }
                *idx += 1;
                st.consume_op();
                if st.flat() && st.angle == 1 {
                    st.saw_extends = false;
                }
            }
            b'|' | b'&' if next != Some(b) && next != Some(b'=') => {
                *idx += 1;
                st.consume_op();
            }
            b'.' => {
                *idx += if rest.starts_with("...") { 3 } else { 1 };
                st.consume_op();
            }
            b'?' if !matches!(next, Some(b'?' | b'.')) => st.step_cond(true, idx)?,
            b':' => st.step_cond(false, idx)?,
            b';' | b'+' if st.brace > 0 => {
                *idx += 1;
                st.saw_token = true;
            }
            b'-' if st.brace > 0
                || ((!st.flat() || st.expecting_type)
                    && next.is_some_and(|n| n.is_ascii_digit())) =>
            {
                *idx += 1;
                st.saw_token = true;
            }
            _ => return None,
        }
        Some(None)
    }

    fn skip_ws_and_comments_from(&self, mut idx: usize, stop_nl: bool) -> Option<usize> {
        while idx < self.bytes.len() {
            let b = self.bytes[idx];
            if b.is_ascii_whitespace() {
                if stop_nl && b == b'\n' {
                    return Some(idx);
                }
                idx += 1;
            } else if self.src[idx..].starts_with("//") {
                if stop_nl {
                    return Some(idx);
                }
                while idx < self.bytes.len() && self.bytes[idx] != b'\n' {
                    idx += 1;
                }
            } else if self.src[idx..].starts_with("/*") {
                let end = self.src[idx + 2..].find("*/").map(|i| idx + 4 + i)?;
                if stop_nl && self.src[idx..end].contains('\n') {
                    return Some(idx);
                }
                idx = end;
            } else {
                break;
            }
        }
        Some(idx)
    }

    pub(super) fn peek_exported_decl_name(&self) -> Option<String> {
        let mut idx = self.skip_ws_and_comments_from(self.pos, false)?;
        let kw_end = scan_ident_end(self.bytes, idx);
        let mut kw = self.src.get(idx..kw_end)?;
        if kw == "async" {
            idx = self.skip_ws_and_comments_from(kw_end, false)?;
            let next_end = scan_ident_end(self.bytes, idx);
            kw = self.src.get(idx..next_end)?;
            idx = next_end;
        } else {
            idx = kw_end;
        }
        if !matches!(kw, "function" | "const" | "let" | "var") {
            return None;
        }
        idx = self.skip_ws_and_comments_from(idx, false)?;
        if kw == "function" && self.bytes.get(idx) == Some(&b'*') {
            idx = self.skip_ws_and_comments_from(idx + 1, false)?;
        }
        let b = *self.bytes.get(idx)?;
        if !is_ident_start(b) {
            return None;
        }
        let end = scan_ident_end(self.bytes, idx);
        Some(self.src[idx..end].to_string())
    }

    pub(super) fn skip_angle_generics(&mut self) -> Result<(), String> {
        let mut depth = 0usize;
        while !self.is_eof() {
            let b = self.bytes[self.pos];
            if matches!(b, b'\'' | b'"') {
                self.skip_string()?;
                continue;
            }
            if self.starts_with("=>") {
                self.pos += 2;
                continue;
            }
            if b == b'<' {
                depth += 1;
            } else if b == b'>' {
                depth -= 1;
                self.pos += 1;
                if depth == 0 {
                    return Ok(());
                }
                continue;
            }
            self.next_char();
        }
        Err("unterminated generic parameter list".to_string())
    }
}

#[derive(Default)]
struct GenericScan {
    angle: usize,
    brace: usize,
    paren: usize,
    bracket: usize,
    saw_token: bool,
    expecting_type: bool,
    saw_extends: bool,
    pending_cond_q: usize,
}

impl GenericScan {
    const fn flat(&self) -> bool {
        self.brace == 0 && self.paren == 0 && self.bracket == 0
    }

    fn consume_atom(&mut self) -> Option<()> {
        if self.flat() && !self.expecting_type {
            return None;
        }
        self.saw_token = true;
        if self.flat() {
            self.expecting_type = false;
        }
        Some(())
    }

    fn consume_op(&mut self) {
        self.saw_token = true;
        if self.flat() {
            self.expecting_type = true;
        }
    }

    fn consume_ident(&mut self, word: &str) -> Option<()> {
        self.saw_token = true;
        if !self.flat() {
            return Some(());
        }
        if self.expecting_type {
            self.expecting_type = TYPE_PREFIX_KW.contains(&word);
        } else if word == "extends" {
            (self.expecting_type, self.saw_extends) = (true, true);
        } else if word == "is" {
            self.expecting_type = true;
        } else {
            return None;
        }
        Some(())
    }

    fn close_angle(&mut self, idx: &mut usize) -> Option<Option<usize>> {
        if !self.flat() {
            (self.angle > 1).then(|| {
                self.angle -= 1;
                *idx += 1;
            })?;
            return Some(None);
        }
        if !self.saw_token || self.expecting_type {
            return None;
        }
        self.angle -= 1;
        *idx += 1;
        if self.angle == 0 {
            return (self.pending_cond_q == 0).then_some(Some(*idx));
        }
        self.expecting_type = false;
        Some(None)
    }

    fn open_delim(&mut self, b: u8, idx: &mut usize) -> Option<()> {
        if b != b'[' && self.flat() && !self.expecting_type {
            return None;
        }
        match b {
            b'{' => self.brace += 1,
            b'(' => self.paren += 1,
            _ => self.bracket += 1,
        }
        self.saw_token = true;
        *idx += 1;
        Some(())
    }

    fn close_delim(&mut self, b: u8, idx: &mut usize) -> Option<()> {
        let depth = match b {
            b'}' => &mut self.brace,
            b')' => &mut self.paren,
            _ => &mut self.bracket,
        };
        if *depth == 0 {
            return None;
        }
        *depth -= 1;
        *idx += 1;
        if self.flat() {
            self.expecting_type = false;
        }
        Some(())
    }

    fn step_cond(&mut self, is_q: bool, idx: &mut usize) -> Option<()> {
        if self.flat() {
            if self.expecting_type
                || (is_q && !self.saw_extends)
                || (!is_q && self.pending_cond_q == 0)
            {
                return None;
            }
            if is_q {
                self.pending_cond_q += 1;
            } else {
                self.pending_cond_q -= 1;
            }
        }
        *idx += 1;
        self.consume_op();
        Some(())
    }
}

fn skip_escape(src: &str, idx: usize) -> usize {
    let next = idx + 1;
    src.get(next..)
        .and_then(|s| s.chars().next())
        .map_or(next, |c| next + c.len_utf8())
}

pub(super) fn scan_ident_end(bytes: &[u8], mut idx: usize) -> usize {
    while idx < bytes.len() && is_ident_continue(bytes[idx]) {
        idx += 1;
    }
    idx
}

pub(super) fn scan_number_end(bytes: &[u8], mut idx: usize) -> usize {
    while idx < bytes.len()
        && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_' || bytes[idx] == b'.')
    {
        idx += 1;
    }
    idx
}

pub(super) fn skip_quoted_checked(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let q = bytes[start];
    let mut idx = start + 1;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\\' => idx = skip_escape(src, idx),
            b'\n' => return None,
            b if b == q => return Some(idx + 1),
            _ => idx += 1,
        }
    }
    None
}

pub(super) fn skip_template_bytes(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut idx = start + 1;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\\' => idx = skip_escape(src, idx),
            b'`' => return Some(idx + 1),
            b'$' if bytes.get(idx + 1) == Some(&b'{') => idx = skip_template_interp(src, idx + 2)?,
            _ => idx += 1,
        }
    }
    None
}

fn skip_template_interp(src: &str, mut idx: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut depth = 1usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'\'' | b'"' => idx = skip_quoted_checked(src, idx)?,
            b'`' => idx = skip_template_bytes(src, idx)?,
            b'{' => {
                depth += 1;
                idx += 1;
            }
            b'}' => {
                depth -= 1;
                idx += 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => idx += 1,
        }
    }
    None
}

const PRIM_TYPE_KW: &[&str] = &[
    "any",
    "unknown",
    "never",
    "void",
    "undefined",
    "null",
    "boolean",
    "number",
    "string",
    "symbol",
    "bigint",
    "object",
    "const",
    "true",
    "false",
];

const TYPE_PREFIX_KW: &[&str] = &[
    "readonly", "keyof", "typeof", "unique", "infer", "new", "abstract", "asserts",
];
