fn push_safe_script_json(out: &mut String, json: &str) {
    if !json.contains(['<', '\u{2028}', '\u{2029}']) {
        out.push_str(json);
        return;
    }
    let mut last = 0_usize;
    for (idx, ch) in json.char_indices() {
        let esc = match ch {
            '<' => "\\u003c",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            _ => continue,
        };
        out.push_str(&json[last..idx]);
        out.push_str(esc);
        last = idx + ch.len_utf8();
    }
    out.push_str(&json[last..]);
}

fn push_safe_live(out: &mut String, live: &str) {
    if !live.contains(['\\', '"', '<']) {
        out.push_str(live);
        return;
    }
    for ch in live.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '<' => {}
            _ => out.push(ch),
        }
    }
}

/// `live` is the polling path. An empty live path is a file that does not refresh.
pub fn page(json: &str, live: &str, zh: bool) -> String {
    let lang = if zh { "zh-CN" } else { "en" };
    let title = if zh { "zniff 分享" } else { "zniff share" };
    let zh_bool = if zh { "true" } else { "false" };
    let mut out = String::with_capacity(PAGE_TEMPLATE.len() + json.len() + live.len() + 64);
    let mut rest = PAGE_TEMPLATE;
    while let Some(pos) = rest.find("__ZNIFF_") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some(tail) = after.strip_prefix("__ZNIFF_LANG__") {
            out.push_str(lang);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_TITLE__") {
            out.push_str(title);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_LIVE__") {
            push_safe_live(&mut out, live);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_ZH_BOOL__") {
            out.push_str(zh_bool);
            rest = tail;
        } else if let Some(tail) = after.strip_prefix("__ZNIFF_INITIAL_JSON__") {
            push_safe_script_json(&mut out, json);
            rest = tail;
        } else {
            out.push_str("__ZNIFF_");
            rest = &after["__ZNIFF_".len()..];
        }
    }
    out.push_str(rest);
    out
}

const PAGE_TEMPLATE: &str = concat!(
    include_str!("viewer_head.html"),
    include_str!("viewer_style.css"),
    include_str!("viewer_mid.html"),
    include_str!("viewer_core.js"),
    include_str!("viewer_render.js"),
    include_str!("viewer_detail.js"),
    include_str!("viewer_app.js"),
    include_str!("viewer_tail.html"),
);

pub fn expired_page(zh: bool) -> String {
    let title = if zh { "分享已结束" } else { "Share ended" };
    let body = if zh {
        "这个分享地址已经停止，或超过了有效期。"
    } else {
        "This share link was stopped, or it is past its expiry."
    };
    format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><link rel=\"icon\" href=\"data:,\"><title>{title}</title></head><body style=\"background:#0d1017;color:#e2e8f0;font:16px sans-serif;padding:24px\"><h1>{title}</h1><p>{body}</p></body></html>",
        lang = if zh { "zh-CN" } else { "en" },
    )
}

pub fn prefers_zh(accept_language: Option<&str>) -> bool {
    let primary = accept_language
        .unwrap_or("")
        .split(',')
        .next()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    primary.is_empty() || primary.to_ascii_lowercase().starts_with("zh")
}
