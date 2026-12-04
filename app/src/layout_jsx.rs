//! JSX element, prop, and child parser used by [`crate::layout_tsx`].

use crate::layout_tsx::{TsxCompiler, transpile_expr_into};

pub(crate) fn parse_jsx_element(
    compiler: &mut TsxCompiler<'_>,
    out: &mut String,
) -> Result<(), String> {
    if compiler.peek() != Some(b'<') {
        return Err("expected `<` at JSX element".to_string());
    }
    compiler.advance(1);
    if compiler.peek() == Some(b'>') {
        compiler.advance(1);
        out.push_str("__zniff_h(__zniff_fragment, null");
        parse_jsx_children(compiler, "", out)?;
        out.push(')');
        return Ok(());
    }

    let tag = read_jsx_name(compiler)?;
    out.push_str("__zniff_h(");
    out.push_str(tag);
    out.push_str(", ");
    parse_jsx_props(compiler, out)?;
    compiler.skip_ws_and_comments()?;
    if compiler.starts_with("/>") {
        compiler.advance(2);
        out.push(')');
        return Ok(());
    }
    if compiler.peek() != Some(b'>') {
        return Err(format!("expected `>` or `/>` in `<{tag}>`"));
    }
    compiler.advance(1);
    parse_jsx_children(compiler, tag, out)?;
    out.push(')');
    Ok(())
}

fn parse_jsx_props(compiler: &mut TsxCompiler<'_>, out: &mut String) -> Result<(), String> {
    let mut count = 0usize;
    loop {
        compiler.skip_ws_and_comments()?;
        if compiler.starts_with("/>") || compiler.peek() == Some(b'>') {
            break;
        }
        if count == 0 {
            out.push_str("{ ");
        } else {
            out.push_str(", ");
        }
        count += 1;
        if compiler.peek() == Some(b'{') {
            let expr = compiler.read_braced_inner()?;
            let trimmed = expr.trim();
            let spread = trimmed
                .strip_prefix("...")
                .ok_or_else(|| format!("invalid JSX spread prop `{{{trimmed}}}`"))?;
            out.push_str("...(");
            transpile_expr_into(spread, out)?;
            out.push(')');
            continue;
        }
        let key = read_jsx_attr_name(compiler)?;
        out.push_str(key);
        compiler.skip_ws_and_comments()?;
        if compiler.peek() == Some(b'=') {
            compiler.advance(1);
            compiler.skip_ws_and_comments()?;
            out.push_str(": ");
            match compiler.peek() {
                Some(b'\'' | b'"') => compiler.push_quoted_json(out)?,
                Some(b'{') => {
                    let inner = compiler.read_braced_inner()?;
                    out.push('(');
                    transpile_expr_into(inner, out)?;
                    out.push(')');
                }
                _ => {
                    return Err(format!(
                        "expected quoted string or `{{expr}}` for prop `{key}`"
                    ));
                }
            }
        } else {
            out.push_str(": true");
        }
    }
    if count == 0 {
        out.push_str("null");
    } else {
        out.push_str(" }");
    }
    Ok(())
}

fn parse_jsx_children(
    compiler: &mut TsxCompiler<'_>,
    closing_tag: &str,
    out: &mut String,
) -> Result<(), String> {
    while !compiler.is_eof() {
        if compiler.starts_with("</") {
            compiler.advance(2);
            let end_tag = if compiler.peek() == Some(b'>') {
                ""
            } else {
                read_jsx_name(compiler)?
            };
            compiler.skip_ws_and_comments()?;
            if compiler.peek() != Some(b'>') {
                return Err(format!("expected `>` in closing tag `</{end_tag}>`"));
            }
            compiler.advance(1);
            if end_tag != closing_tag {
                return Err(format!(
                    "mismatched JSX closing tag `</{end_tag}>`, expected `</{closing_tag}>`"
                ));
            }
            return Ok(());
        }
        if compiler.peek() == Some(b'<') {
            out.push_str(", ");
            parse_jsx_element(compiler, out)?;
            continue;
        }
        if compiler.peek() == Some(b'{') {
            let inner = compiler.read_braced_inner()?;
            let before = out.len();
            out.push_str(", (");
            let expr_start = out.len();
            transpile_expr_into(inner, out)?;
            if out[expr_start..].trim().is_empty() {
                out.truncate(before);
            } else {
                out.push(')');
            }
            continue;
        }
        let raw = compiler.take_jsx_text();
        push_clean_jsx_text(raw, out);
    }
    Err(format!("unclosed JSX tag `<{closing_tag}>`"))
}

#[inline(always)]
fn read_jsx_name<'a>(compiler: &mut TsxCompiler<'a>) -> Result<&'a str, String> {
    compiler.skip_ws_and_comments()?;
    compiler
        .take_ident_slice(true)
        .ok_or_else(|| "expected JSX tag name".to_string())
}

#[inline(always)]
fn read_jsx_attr_name<'a>(compiler: &mut TsxCompiler<'a>) -> Result<&'a str, String> {
    compiler
        .take_ident_slice(false)
        .ok_or_else(|| "expected JSX attribute name".to_string())
}

fn push_clean_jsx_text(raw: &str, out: &mut String) {
    if raw.is_empty() {
        return;
    }
    if memchr::memchr(b'\n', raw.as_bytes()).is_none() {
        out.push_str(", ");
        push_json_string(raw, out);
        return;
    }
    if raw.bytes().all(|b| b.is_ascii_whitespace()) {
        return;
    }
    let mut parts = Vec::new();
    let total = raw.split('\n').count();
    for (idx, line) in raw.split('\n').enumerate() {
        let trimmed = if idx == 0 {
            line.trim_end()
        } else if idx + 1 == total {
            line.trim_start()
        } else {
            line.trim()
        };
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    if !parts.is_empty() {
        out.push_str(", ");
        let joined = parts.join(" ");
        push_json_string(&joined, out);
    }
}

#[inline(always)]
fn push_json_string(text: &str, out: &mut String) {
    if text
        .bytes()
        .all(|b| b >= 0x20 && b != b'"' && b != b'\\' && b.is_ascii())
    {
        out.push('"');
        out.push_str(text);
        out.push('"');
    } else if let Ok(encoded) = serde_json::to_string(text) {
        out.push_str(&encoded);
    } else {
        out.push_str("\"\"");
    }
}
