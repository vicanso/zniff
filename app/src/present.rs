pub use zniff_core::present::*;

/// Parses HTML or Markdown bodies into an [`nsh_base::text_view::Document`] when
/// `content_type` indicates `html` or `markdown` and the parsed document has at
/// least one visible block (empty SPA shells return `None`).
#[cfg(any(feature = "desktop", target_arch = "wasm32"))]
pub fn parse_text_view_doc(
    content_type: Option<&str>,
    bytes: &[u8],
) -> Option<nsh_base::text_view::Document> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.trim().is_empty() {
        return None;
    }
    let kind = content_type.unwrap_or("").to_ascii_lowercase();
    let doc = if kind.contains("markdown") {
        nsh_base::text_view::Parser::new().markdown(text)
    } else if kind.contains("html") {
        nsh_base::text_view::Parser::new().html(text)
    } else {
        return None;
    };
    (!doc.blocks.is_empty()).then_some(doc)
}

#[cfg(all(test, any(feature = "desktop", target_arch = "wasm32")))]
mod ui_present_tests {
    use super::parse_text_view_doc;

    #[test]
    fn parses_text_view_html_and_markdown_blocks() {
        assert!(parse_text_view_doc(Some("text/html"), b"<h1>Hello</h1><p>World</p>").is_some());
        assert!(parse_text_view_doc(Some("text/markdown"), b"# Hello\n\n- item").is_some());
        assert!(
            parse_text_view_doc(
                Some("text/html"),
                b"<!doctype html><html><head><script src='a.js'></script></head><body><div id='app'></div></body></html>"
            )
            .is_none()
        );
        assert!(parse_text_view_doc(Some("application/json"), b"{\"a\":1}").is_none());
    }
}
