//! cURL CLI command parser with POSIX/ANSI-C `$'...'` quoting support.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurlFormPartKind {
    Text,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlFormPart {
    pub name: String,
    pub kind: CurlFormPartKind,
    pub value: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub form_parts: Vec<CurlFormPart>,
}

#[derive(Default)]
struct CurlParseState {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    data_parts: Vec<String>,
    form_parts: Vec<CurlFormPart>,
    saw_json: bool,
    saw_head: bool,
    saw_get: bool,
}

impl CurlParseState {
    fn apply_token(&mut self, tokens: &[String], index: &mut usize) -> Option<()> {
        let token = tokens[*index].as_str();
        let (flag, inline) = split_flag(token);
        let arg = |index: &mut usize| -> Option<String> {
            if let Some(inline) = inline {
                return Some(inline.to_string());
            }
            *index += 1;
            tokens.get(*index).cloned()
        };
        match flag {
            "-X" | "--request" => self.method = arg(index)?,
            "-H" | "--header" => {
                let header = arg(index)?;
                let (name, value) = header.split_once(':')?;
                self.headers
                    .push((name.trim().to_string(), value.trim().to_string()));
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                self.data_parts.push(arg(index)?);
            }
            "--data-urlencode" => {
                let raw = arg(index)?;
                self.data_parts.push(encode_curl_data_urlencode(&raw));
            }
            "-F" | "--form" => {
                let raw = arg(index)?;
                self.form_parts.push(parse_curl_form_arg(&raw, false)?);
            }
            "--form-string" => {
                let raw = arg(index)?;
                self.form_parts.push(parse_curl_form_arg(&raw, true)?);
            }
            "--json" => {
                self.data_parts.push(arg(index)?);
                self.saw_json = true;
            }
            "-I" | "--head" => self.saw_head = true,
            "-G" | "--get" => self.saw_get = true,
            "--url" => self.url = arg(index)?,
            "-A" | "--user-agent" => {
                self.headers.push(("User-Agent".into(), arg(index)?));
            }
            "-e" | "--referer" => {
                self.headers.push(("Referer".into(), arg(index)?));
            }
            "-b" | "--cookie" => {
                self.headers.push(("Cookie".into(), arg(index)?));
            }
            "-u" | "--user" | "-x" | "--proxy" | "-o" | "--output" | "-m" | "--max-time"
            | "--connect-timeout" | "-w" | "--write-out" => {
                let _ = arg(index)?;
            }
            other if other.starts_with('-') => {
                if !other.starts_with("--")
                    && other[1..].chars().all(|c| {
                        matches!(
                            c,
                            's' | 'S' | 'L' | 'k' | 'v' | 'i' | 'f' | 'N' | '4' | '6' | 'I' | 'G'
                        )
                    })
                {
                    if other.contains('I') {
                        self.saw_head = true;
                    }
                    if other.contains('G') {
                        self.saw_get = true;
                    }
                }
            }
            other if self.url.is_empty() => self.url = other.to_string(),
            _ => {}
        }
        Some(())
    }

    fn finalize(mut self) -> Option<CurlRequest> {
        if self.url.is_empty() {
            return None;
        }
        if self.saw_json {
            if !self
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            {
                self.headers
                    .push(("Content-Type".into(), "application/json".into()));
            }
            if !self
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
            {
                self.headers
                    .push(("Accept".into(), "application/json".into()));
            }
        }
        let saw_body = !self.data_parts.is_empty() || !self.form_parts.is_empty();
        let joined_data = self.data_parts.join("&");
        let body = if self.saw_get {
            if !joined_data.is_empty() {
                self.url = append_query_to_url(&self.url, &joined_data);
            }
            String::new()
        } else {
            joined_data
        };
        let method = if !self.method.is_empty() {
            self.method
        } else if self.saw_head {
            "HEAD".into()
        } else if self.saw_get {
            "GET".into()
        } else if saw_body {
            "POST".into()
        } else {
            "GET".into()
        };
        Some(CurlRequest {
            method,
            url: self.url,
            headers: self.headers,
            body,
            form_parts: self.form_parts,
        })
    }
}

/// Parses a single curl command. Supports `-X`/`--request`, `-H`/`--header`,
/// `--url`, `-I`/`--head`, `-G`/`--get`, `--json`, `--data-urlencode`,
/// `-F`/`--form`/`--form-string`, and
/// `-d`/`--data`/`--data-raw`/`--data-binary`/`--data-ascii` (joining multiple
/// data flags with `&`), with shell quotes and continuations. Unknown flags are ignored.
pub fn parse_curl(text: &str) -> Option<CurlRequest> {
    let tokens = shell_tokens(text);
    if tokens.is_empty() {
        return None;
    }
    let mut index = usize::from(tokens[0] == "curl");
    let mut state = CurlParseState::default();
    while index < tokens.len() {
        state.apply_token(&tokens, &mut index)?;
        index += 1;
    }
    state.finalize()
}

fn encode_curl_data_urlencode(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix('=') {
        percent_encode_curl_component(rest)
    } else if let Some((name, content)) = raw.split_once('=') {
        format!("{name}={}", percent_encode_curl_component(content))
    } else {
        percent_encode_curl_component(raw)
    }
}

fn percent_encode_curl_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn append_query_to_url(url: &str, query: &str) -> String {
    let (base, frag) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let mut out = String::with_capacity(url.len() + query.len() + 1);
    out.push_str(base);
    if base.contains('?') {
        if !base.ends_with('?') && !base.ends_with('&') {
            out.push('&');
        }
    } else {
        out.push('?');
    }
    out.push_str(query);
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn decode_ansi_c_segment(rest: &str) -> (String, usize) {
    let bytes = rest.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let ch = rest[i..].chars().next().unwrap_or('\0');
        let ch_len = ch.len_utf8();
        if ch == '\'' {
            return (String::from_utf8_lossy(&out).into_owned(), i + 1);
        }
        if ch != '\\' {
            out.extend_from_slice(&bytes[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        i += 1;
        if i >= bytes.len() {
            out.push(b'\\');
            break;
        }
        let esc = rest[i..].chars().next().unwrap_or('\0');
        i += esc.len_utf8();
        decode_ansi_c_escape(esc, rest, &mut i, &mut out);
    }
    (String::from_utf8_lossy(&out).into_owned(), bytes.len())
}

fn decode_ansi_c_escape(esc: char, rest: &str, i: &mut usize, out: &mut Vec<u8>) {
    let bytes = rest.as_bytes();
    match esc {
        'a' => out.push(0x07),
        'b' => out.push(0x08),
        'e' | 'E' => out.push(0x1b),
        'f' => out.push(0x0c),
        'n' => out.push(b'\n'),
        'r' => out.push(b'\r'),
        't' => out.push(b'\t'),
        'v' => out.push(0x0b),
        '\\' => out.push(b'\\'),
        '\'' => out.push(b'\''),
        '"' => out.push(b'"'),
        '?' => out.push(b'?'),
        'x' => {
            let mut hex_len = 0;
            while hex_len < 2
                && *i + hex_len < bytes.len()
                && bytes[*i + hex_len].is_ascii_hexdigit()
            {
                hex_len += 1;
            }
            if hex_len > 0
                && let Ok(val) = u8::from_str_radix(&rest[*i..*i + hex_len], 16)
            {
                out.push(val);
                *i += hex_len;
            } else {
                out.extend_from_slice(b"\\x");
            }
        }
        'u' | 'U' => {
            let max_digits = if esc == 'u' { 4 } else { 8 };
            let mut hex_len = 0;
            while hex_len < max_digits
                && *i + hex_len < bytes.len()
                && bytes[*i + hex_len].is_ascii_hexdigit()
            {
                hex_len += 1;
            }
            if hex_len > 0
                && let Ok(code) = u32::from_str_radix(&rest[*i..*i + hex_len], 16)
                && let Some(decoded) = char::from_u32(code)
            {
                let mut buf = [0u8; 4];
                out.extend_from_slice(decoded.encode_utf8(&mut buf).as_bytes());
                *i += hex_len;
            } else {
                out.push(b'\\');
                out.push(esc as u8);
            }
        }
        '0'..='7' => {
            let mut oct = (esc as u8 - b'0') as u32;
            let mut count = 1;
            while count < 3 && *i < bytes.len() && matches!(bytes[*i], b'0'..=b'7') {
                oct = oct * 8 + (bytes[*i] - b'0') as u32;
                *i += 1;
                count += 1;
            }
            out.push((oct & 0xff) as u8);
        }
        other => {
            out.push(b'\\');
            let mut buf = [0u8; 4];
            out.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
        }
    }
}

fn shell_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < input.len() {
        let rest = &input[i..];
        let ch = rest.chars().next().unwrap_or('\0');
        let ch_len = ch.len_utf8();
        if let Some(mark) = quote {
            i += ch_len;
            if ch == mark {
                quote = None;
            } else if ch == '\\' && mark == '"' {
                let after = &input[i..];
                if after.starts_with("\r\n") {
                    i += 2;
                } else if after.starts_with('\n') {
                    i += 1;
                } else if let Some(next) = after.chars().next() {
                    current.push(next);
                    i += next.len_utf8();
                }
            } else {
                current.push(ch);
            }
            continue;
        }
        if rest.starts_with("$'") {
            i += 2;
            in_token = true;
            let (decoded, consumed) = decode_ansi_c_segment(&input[i..]);
            current.push_str(&decoded);
            i += consumed;
            continue;
        }
        i += ch_len;
        match ch {
            '\'' | '"' => {
                in_token = true;
                quote = Some(ch);
            }
            '\\' => {
                let after = &input[i..];
                if after.starts_with("\r\n") {
                    i += 2;
                } else if after.starts_with('\n') {
                    i += 1;
                } else if let Some(next) = after.chars().next() {
                    in_token = true;
                    current.push(next);
                    i += next.len_utf8();
                }
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                in_token = true;
                current.push(ch);
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

fn split_flag(token: &str) -> (&str, Option<&str>) {
    const FLAGS: &[&str] = &[
        "--connect-timeout",
        "--data-urlencode",
        "--data-binary",
        "--data-raw",
        "--data-ascii",
        "--form-string",
        "--user-agent",
        "--write-out",
        "--max-time",
        "--request",
        "--header",
        "--referer",
        "--cookie",
        "--output",
        "--proxy",
        "--data",
        "--form",
        "--json",
        "--url",
        "--user",
        "-X",
        "-H",
        "-d",
        "-F",
        "-A",
        "-e",
        "-b",
        "-u",
        "-x",
        "-o",
        "-m",
        "-w",
    ];
    for flag in FLAGS {
        if token == *flag {
            return (flag, None);
        }
        if let Some(rest) = token.strip_prefix(flag) {
            if flag.starts_with("--") {
                if let Some(rest) = rest.strip_prefix('=') {
                    return (flag, Some(rest));
                }
            } else if !rest.is_empty() && !rest.starts_with('-') {
                return (flag, Some(rest));
            }
        }
    }
    (token, None)
}

fn parse_curl_form_arg(raw: &str, literal_string: bool) -> Option<CurlFormPart> {
    let (raw_name, rhs) = raw.split_once('=')?;
    let name = raw_name.trim();
    if name.is_empty() {
        return None;
    }
    if literal_string {
        return Some(CurlFormPart {
            name: name.to_string(),
            kind: CurlFormPartKind::Text,
            value: rhs.to_string(),
            filename: None,
            content_type: None,
        });
    }
    let (head, filename, content_type) = split_curl_form_rhs(rhs);
    if let Some(path_raw) = head.strip_prefix('@') {
        Some(CurlFormPart {
            name: name.to_string(),
            kind: CurlFormPartKind::File,
            value: strip_matching_quotes(path_raw.trim()),
            filename,
            content_type,
        })
    } else {
        Some(CurlFormPart {
            name: name.to_string(),
            kind: CurlFormPartKind::Text,
            value: head.to_string(),
            filename,
            content_type,
        })
    }
}

fn unquoted_semicolon_offsets(rhs: &str) -> Vec<usize> {
    let mut offsets = Vec::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in rhs.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch == ';' && !in_quotes {
            offsets.push(idx);
        }
    }
    offsets
}

fn parse_form_attr_kv(seg: &str) -> Option<(&str, String)> {
    let (key, val) = seg.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key, strip_matching_quotes(val.trim())))
}

fn parse_form_attr_suffix(
    segments: &[&str],
    start: usize,
) -> Option<(Option<String>, Option<String>)> {
    let mut filename = None;
    let mut content_type = None;
    let mut saw_primary = false;
    let mut prev_was_type = false;
    for seg in &segments[start..] {
        let trimmed = seg.trim();
        if trimmed.is_empty() {
            prev_was_type = false;
            continue;
        }
        let (key, val) = parse_form_attr_kv(trimmed)?;
        if key.eq_ignore_ascii_case("type") {
            if !val.is_empty() {
                content_type = Some(val);
            }
            saw_primary = true;
            prev_was_type = true;
        } else if key.eq_ignore_ascii_case("filename") {
            if !val.is_empty() {
                filename = Some(val);
            }
            saw_primary = true;
            prev_was_type = false;
        } else if prev_was_type && key.eq_ignore_ascii_case("charset") {
            if let Some(ct) = content_type.as_mut()
                && !val.is_empty()
            {
                ct.push_str("; charset=");
                ct.push_str(&val);
            }
        } else {
            return None;
        }
    }
    saw_primary.then_some((filename, content_type))
}

fn split_curl_form_rhs(rhs: &str) -> (&str, Option<String>, Option<String>) {
    let offsets = unquoted_semicolon_offsets(rhs);
    if offsets.is_empty() {
        return (rhs, None, None);
    }
    let mut segments = Vec::with_capacity(offsets.len() + 1);
    let mut prev = 0;
    for &off in &offsets {
        segments.push(&rhs[prev..off]);
        prev = off + 1;
    }
    segments.push(&rhs[prev..]);
    for idx in 1..segments.len() {
        if let Some((filename, content_type)) = parse_form_attr_suffix(&segments, idx) {
            return (&rhs[..offsets[idx - 1]], filename, content_type);
        }
    }
    (rhs, None, None)
}

fn strip_matching_quotes(text: &str) -> String {
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        let inner = &text[1..text.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        text.to_string()
    }
}
