use super::*;

fn assert_span_invariants(line: &str, spans: &[(Range<usize>, EditorToken)]) {
    let mut prev_end = 0usize;
    for (range, _) in spans {
        assert!(
            range.start < range.end,
            "span {range:?} in {line:?} must be non-empty"
        );
        assert!(
            range.end <= line.len(),
            "span {range:?} exceeds line length {} in {line:?}",
            line.len()
        );
        assert!(
            line.is_char_boundary(range.start) && line.is_char_boundary(range.end),
            "span {range:?} must lie on UTF-8 char boundaries in {line:?}"
        );
        assert!(
            prev_end <= range.start,
            "span {range:?} overlaps or precedes previous end {prev_end} in {line:?}"
        );
        prev_end = range.end;
    }
}

fn scan_tokens(
    spec: LangSpec,
    line: &str,
    mode: LineMode,
) -> (Vec<(Range<usize>, EditorToken)>, LineMode) {
    let mut out = Vec::new();
    let next = scan_line(&spec, line, mode, &mut out);
    assert_span_invariants(line, &out);
    (out, next)
}

#[test]
fn highlights_json_keys_values_and_literals() {
    let line = r#"  "host": "api.vicanso.dev", "ok": true, "ms": -42, "op": "a=>b""#;
    let (toks, next) = scan_tokens(JSON_SPEC, line, LineMode::Normal);
    assert_eq!(next, LineMode::Normal);
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "\"host\"" && *t == EditorToken::Attr)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "\"api.vicanso.dev\"" && *t == EditorToken::String)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "true" && *t == EditorToken::Number)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "-42" && *t == EditorToken::Number)
    );
    assert!(
        !toks.iter().any(|(_, t)| *t == EditorToken::Operator),
        "JSON punctuation must not emit Operator tokens: {toks:?}"
    );
}

#[test]
fn highlights_tsx_html_toml_diff_and_multiline_state() {
    // Multiline block comment state carries across lines and converges back to Normal.
    let mut mode = LineMode::Normal;
    let mut spans = Vec::new();
    mode = scan_line(&JS_SPEC, "/* open", mode, &mut spans);
    assert_span_invariants("/* open", &spans);
    assert_eq!(mode, LineMode::BlockComment);
    assert_eq!(spans, vec![(0..7, EditorToken::Comment)]);

    spans.clear();
    let cont = "still comment */ export const x = 1;";
    mode = scan_line(&JS_SPEC, cont, mode, &mut spans);
    assert_span_invariants(cont, &spans);
    assert_eq!(mode, LineMode::Normal);
    assert!(
        spans
            .iter()
            .any(|(r, t)| r == &(0..16) && *t == EditorToken::Comment)
    );
    assert!(spans.iter().any(|(_, t)| *t == EditorToken::Keyword));
    assert!(
        spans
            .iter()
            .any(|(r, t)| &cont[r.clone()] == "=" && *t == EditorToken::Operator)
    );
    assert!(spans.iter().any(|(_, t)| *t == EditorToken::Number));

    // HTML multiline comment + tag/attr/string.
    spans.clear();
    mode = scan_line(&MARKUP_SPEC, "<!-- hidden", LineMode::Normal, &mut spans);
    assert_span_invariants("<!-- hidden", &spans);
    assert_eq!(mode, LineMode::HtmlComment);
    spans.clear();
    let html_line = "end --><div id=\"app\">hi</div>";
    mode = scan_line(&MARKUP_SPEC, html_line, mode, &mut spans);
    assert_span_invariants(html_line, &spans);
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
    let (hdr_toks, _) = scan_tokens(DIFF_SPEC, "@@ -1,3 +1,4 @@", LineMode::Normal);
    assert_eq!(hdr_toks, vec![(0..15, EditorToken::Keyword)]);
}

#[test]
fn highlights_markdown_bold_and_italic_markers() {
    let line = "Check **bold** __strong__ *italic* _vicanso_ ***both*** and [api.vicanso.dev]";
    let (toks, _) = scan_tokens(MD_SPEC, line, LineMode::Normal);
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "**bold**" && *t == EditorToken::Bold)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "__strong__" && *t == EditorToken::Bold)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "*italic*" && *t == EditorToken::Italic)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "_vicanso_" && *t == EditorToken::Italic)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "***both***" && *t == EditorToken::Bold)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "[api.vicanso.dev]" && *t == EditorToken::Attr)
    );

    let (heading, _) = scan_tokens(MD_SPEC, "## api.vicanso.dev", LineMode::Normal);
    assert_eq!(heading, vec![(0..18, EditorToken::Keyword)]);
    let (quote, _) = scan_tokens(MD_SPEC, "> *quoted*", LineMode::Normal);
    assert_eq!(quote, vec![(0..10, EditorToken::Comment)]);
}

#[test]
fn markdown_inline_code_escapes_and_utf8_boundaries() {
    let code_line = "`*not italic* __not bold__` and **use `code` here** and *a `*` b*";
    let (code_toks, _) = scan_tokens(MD_SPEC, code_line, LineMode::Normal);
    assert!(code_toks.iter().any(|(r, t)| {
        &code_line[r.clone()] == "`*not italic* __not bold__`" && *t == EditorToken::String
    }));
    assert!(
        !code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == "*not italic*" && *t == EditorToken::Italic)
    );
    assert!(
        code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == "`code`" && *t == EditorToken::String)
    );
    assert!(
        code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == "**use " && *t == EditorToken::Bold)
    );
    assert!(
        code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == " here**" && *t == EditorToken::Bold)
    );
    assert!(
        code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == "`*`" && *t == EditorToken::String)
    );
    assert!(
        code_toks
            .iter()
            .any(|(r, t)| &code_line[r.clone()] == "*a " && *t == EditorToken::Italic)
    );

    let esc_line = r"\*plain\* \_plain\_ \*\*plain\*\* \`plain\` *keep \* inside*";
    let (esc_toks, _) = scan_tokens(MD_SPEC, esc_line, LineMode::Normal);
    assert_eq!(esc_toks.len(), 1);
    assert_eq!(esc_toks[0].1, EditorToken::Italic);
    assert_eq!(&esc_line[esc_toks[0].0.clone()], r"*keep \* inside*");

    // Backslash escapes only one delimiter char, so `\**em*` still opens `*em*`.
    let partial_esc = r"\**em*";
    let (partial_toks, _) = scan_tokens(MD_SPEC, partial_esc, LineMode::Normal);
    assert_eq!(partial_toks.len(), 1);
    assert_eq!(partial_toks[0].1, EditorToken::Italic);
    assert_eq!(&partial_esc[partial_toks[0].0.clone()], "*em*");

    let utf8_line = "  * bullet with **中文** and _测试_ plus `代码`";
    let (utf8_toks, _) = scan_tokens(MD_SPEC, utf8_line, LineMode::Normal);
    assert!(
        utf8_toks
            .iter()
            .any(|(r, t)| &utf8_line[r.clone()] == "**中文**" && *t == EditorToken::Bold)
    );
    assert!(
        utf8_toks
            .iter()
            .any(|(r, t)| &utf8_line[r.clone()] == "_测试_" && *t == EditorToken::Italic)
    );
    assert!(
        utf8_toks
            .iter()
            .any(|(r, t)| &utf8_line[r.clone()] == "`代码`" && *t == EditorToken::String)
    );
}

#[test]
fn markdown_snake_case_and_intraword_underscores_are_not_italicized() {
    for line in [
        "snake_case_identifier and api_v1_host",
        "foo__bar__baz and a_b_c_d",
        "prefix _unclosed_midword and 中文_标识符_测试",
        "2 * 3 * 4 and * spaced * and _ spaced _",
        "**** ---- ____",
    ] {
        let (toks, _) = scan_tokens(MD_SPEC, line, LineMode::Normal);
        assert!(
            !toks
                .iter()
                .any(|(_, t)| matches!(t, EditorToken::Bold | EditorToken::Italic)),
            "unexpected Bold/Italic in {line:?}: {toks:?}"
        );
    }

    // Properly bounded outer underscores allow internal underscores, and isolated __init__ bolds.
    let line = "_snake_inside_ and (__init__),";
    let (toks, _) = scan_tokens(MD_SPEC, line, LineMode::Normal);
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "_snake_inside_" && *t == EditorToken::Italic)
    );
    assert!(
        toks.iter()
            .any(|(r, t)| &line[r.clone()] == "__init__" && *t == EditorToken::Bold)
    );
}

#[test]
fn highlights_js_and_rust_operators_without_breaking_precedence() {
    let ts_line = "const f = (a, b) => a !== b && c >= 10 || !d ?? (a + b * 2 - 1);";
    let (ts_toks, _) = scan_tokens(JS_SPEC, ts_line, LineMode::Normal);
    let ops: Vec<&str> = ts_toks
        .iter()
        .filter(|(_, t)| *t == EditorToken::Operator)
        .map(|(r, _)| &ts_line[r.clone()])
        .collect();
    assert_eq!(
        ops,
        vec!["=", "=>", "!==", "&&", ">=", "||", "!", "??", "+", "*", "-"]
    );
    assert!(
        ts_toks
            .iter()
            .any(|(r, t)| &ts_line[r.clone()] == "const" && *t == EditorToken::Keyword)
    );

    let rs_line = "fn go(x: i32) -> i32 { for i in 0..=x { a += 1; } a-1 + -5 }";
    let (rs_toks, _) = scan_tokens(C_SPEC, rs_line, LineMode::Normal);
    let rs_ops: Vec<&str> = rs_toks
        .iter()
        .filter(|(_, t)| *t == EditorToken::Operator)
        .map(|(r, _)| &rs_line[r.clone()])
        .collect();
    assert_eq!(rs_ops, vec!["->", "..=", "+=", "-", "+"]);
    assert!(
        rs_toks
            .iter()
            .any(|(r, t)| &rs_line[r.clone()] == "in" && *t == EditorToken::Keyword)
    );
    assert!(
        rs_toks
            .iter()
            .any(|(r, t)| &rs_line[r.clone()] == "-5" && *t == EditorToken::Number)
    );
    assert!(
        rs_toks
            .iter()
            .any(|(r, t)| &rs_line[r.clone()] == "1" && *t == EditorToken::Number)
    );
}

#[test]
fn highlights_python_operators_and_preserves_string_comment_jsx_precedence() {
    let py_line = "x := a // b ** 2 # x => y != z";
    let (py_toks, _) = scan_tokens(HASH_SPEC, py_line, LineMode::Normal);
    let py_ops: Vec<&str> = py_toks
        .iter()
        .filter(|(_, t)| *t == EditorToken::Operator)
        .map(|(r, _)| &py_line[r.clone()])
        .collect();
    assert_eq!(py_ops, vec![":=", "//", "**"]);
    assert!(
        py_toks
            .iter()
            .any(|(r, t)| &py_line[r.clone()] == "# x => y != z" && *t == EditorToken::Comment)
    );

    let url_line = r#"const u = "https://api.vicanso.dev/v1?a=1&b=2"; /* a => b */ // x -> y"#;
    let (url_toks, _) = scan_tokens(JS_SPEC, url_line, LineMode::Normal);
    let url_ops: Vec<&str> = url_toks
        .iter()
        .filter(|(_, t)| *t == EditorToken::Operator)
        .map(|(r, _)| &url_line[r.clone()])
        .collect();
    assert_eq!(url_ops, vec!["="]);

    let jsx_line = r#"const el = <Card title="中文" count={a >>>= 1} />; // 注释 α => β"#;
    let (jsx_toks, _) = scan_tokens(JS_SPEC, jsx_line, LineMode::Normal);
    assert!(
        jsx_toks
            .iter()
            .any(|(r, t)| &jsx_line[r.clone()] == "Card" && *t == EditorToken::Title)
    );
    assert!(
        jsx_toks
            .iter()
            .any(|(r, t)| &jsx_line[r.clone()] == ">>>=" && *t == EditorToken::Operator)
    );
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

#[test]
fn highlighter_pipeline_emits_monotonic_non_overlapping_tokens_across_modes() {
    for (spec, lines) in [
        (
            MD_SPEC,
            [
                "# api.vicanso.dev",
                "**bold** and _italic_ with snake_case and `code`",
                "> quoted",
            ]
            .as_slice(),
        ),
        (
            JS_SPEC,
            [
                "export const fn = (x) => x !== 0 ? x + 1 : -1;",
                "/* block",
                "still */ return ...items;",
            ]
            .as_slice(),
        ),
        (
            DIFF_SPEC,
            ["--- a/api.vicanso.dev", "-old", "+new"].as_slice(),
        ),
    ] {
        let mut hl = NativeHighlighter::new(spec);
        let mut mode = LineMode::Normal;
        let mut tokens = EditorTokens::default();
        for (idx, line) in lines.iter().enumerate() {
            mode = hl.scan_line_into(line, mode);
            assert_span_invariants(line, &hl.spans);
            tokens.line(idx, hl.spans.drain(..));
        }
        assert_eq!(tokens.len(), lines.len());
    }
}

#[test]
fn all_lang_spec_slices_are_sorted_and_minified_line_is_capped() {
    for spec in [
        JSON_SPEC,
        JS_SPEC,
        MARKUP_SPEC,
        CONFIG_SPEC,
        HASH_SPEC,
        C_SPEC,
        MD_SPEC,
        DIFF_SPEC,
    ] {
        assert!(spec.keywords.is_sorted(), "keywords must be sorted");
        assert!(spec.builtins.is_sorted(), "builtins must be sorted");
        assert!(spec.literals.is_sorted(), "literals must be sorted");
    }
    assert!(C_SPEC.keywords.binary_search(&"SELECT").is_ok());
    assert!(C_SPEC.keywords.binary_search(&"!important").is_ok());
    assert!(JS_SPEC.literals.binary_search(&"Infinity").is_ok());

    let mut minified = String::from("const host=\"api.vicanso.dev\";");
    while minified.len() < 48_000 {
        minified.push_str("return true;");
    }
    let mut spans = Vec::new();
    let mode = scan_line(&JS_SPEC, &minified, LineMode::Normal, &mut spans);
    assert_span_invariants(&minified, &spans);
    assert_eq!(mode, LineMode::Normal);
    assert!(spans.iter().all(|(r, _)| r.end <= MAX_LINE_HIGHLIGHT_BYTES));

    let mut hl = NativeHighlighter::new(JS_SPEC);
    assert_eq!(
        hl.scan_line_into("export const a = 1;", LineMode::Normal),
        LineMode::Normal
    );
    let spans_cap = hl.spans.capacity();
    assert!(spans_cap > 0);
    assert_eq!(
        hl.scan_line_into("return false;", LineMode::Normal),
        LineMode::Normal
    );
    assert_eq!(hl.spans.capacity(), spans_cap);
}
