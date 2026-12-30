use crate::json_tree::{JsonBody, json_tree_search_hits};
use crate::prelude::*;

#[derive(Clone, Copy)]
pub struct BodySearchSignals {
    pub search: Signal<String>,
    pub body: Signal<String>,
    pub hex: Signal<Vec<u8>>,
    pub form: Signal<Vec<HeaderLine>>,
    pub json: Signal<Option<JsonBody>>,
    pub tree_flag: Signal<bool>,
    pub pane_width: Signal<f32>,
}

/// Clean line-filter result for `Editor` code bodies without `[L{n}] ` text prefixes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilteredCodeLines {
    pub hits: usize,
    pub text: String,
    pub line_numbers: Arc<Vec<u32>>,
}

fn count_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(hit) = present::find_bytes_ascii_ignore_case(haystack, needle, pos) {
        count += 1;
        pos = hit + needle.len();
    }
    count
}

/// Case-insensitive line search returning prefix-free matching lines and 1-based original line numbers.
pub fn filter_code_body_lines(text: &str, query: &str) -> FilteredCodeLines {
    let trimmed = query.trim();
    if trimmed.is_empty() || text.is_empty() {
        return FilteredCodeLines {
            hits: 0,
            text: text.to_string(),
            line_numbers: Arc::new(Vec::new()),
        };
    }
    let ascii_query = trimmed.is_ascii().then_some(trimmed.as_bytes());
    let lower_query = trimmed.to_lowercase();
    let mut hits = 0usize;
    let mut out = String::new();
    let mut line_numbers = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let line_hits = match ascii_query {
            Some(needle) if line.is_ascii() => count_ascii_ignore_case(line.as_bytes(), needle),
            _ => line.to_lowercase().matches(&lower_query).count(),
        };
        if line_hits > 0 {
            hits += line_hits;
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
            line_numbers.push(u32::try_from(idx + 1).unwrap_or(u32::MAX));
        }
    }
    FilteredCodeLines {
        hits,
        text: out,
        line_numbers: Arc::new(line_numbers),
    }
}

pub fn filtered_plain_body(body: &str, hex: &[u8], pane_width: f32, query: &str) -> String {
    if query.trim().is_empty() {
        return if hex.is_empty() {
            body.to_string()
        } else {
            hex_display_rows(hex, hex_cols_for_pane(pane_width))
        };
    }
    if hex.is_empty() {
        present::filter_body_lines(body, query).1
    } else {
        let source = hex_display_rows(hex, hex_cols_for_pane(pane_width));
        present::filter_body_lines(&source, query).1
    }
}

pub fn filtered_form_lines(lines: &[HeaderLine], query: &str) -> Vec<HeaderLine> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return lines.to_vec();
    }
    lines
        .iter()
        .filter(|l| {
            l.name.to_ascii_lowercase().contains(&q)
                || l.value.to_ascii_lowercase().contains(&q)
                || l.hint
                    .as_ref()
                    .is_some_and(|h| h.to_ascii_lowercase().contains(&q))
        })
        .cloned()
        .collect()
}

pub fn body_search_hit_count(signals: BodySearchSignals, query: &str) -> usize {
    let q = query.trim();
    if q.is_empty() {
        return 0;
    }
    if signals.tree_flag.get()
        && let Some(hits) = signals
            .json
            .with(|jb| jb.as_ref().map(|jb| json_tree_search_hits(jb, q)))
    {
        return hits;
    }
    if !signals.form.with(Vec::is_empty) {
        return signals
            .form
            .with(|lines| filtered_form_lines(lines, q).len());
    }
    let hex_empty = signals.hex.with(Vec::is_empty);
    if hex_empty {
        signals
            .body
            .with(|src| present::filter_body_lines(src, q).0)
    } else {
        let pane_w = signals.pane_width.get();
        signals.hex.with(|bytes| {
            let src = hex_display_rows(bytes, hex_cols_for_pane(pane_w));
            present::filter_body_lines(&src, q).0
        })
    }
}

pub fn next_paged_match_offset(full_text: &str, window: TextWindow, query: &str) -> Option<usize> {
    let q = query.trim();
    if q.is_empty() || full_text.is_empty() {
        return None;
    }
    let end = window.end.min(full_text.len());
    let start = window.offset.min(full_text.len());
    let hit = if q.is_ascii() {
        let bytes = full_text.as_bytes();
        let needle = q.as_bytes();
        present::find_bytes_ascii_ignore_case(bytes, needle, end)
            .or_else(|| present::find_bytes_ascii_ignore_case(&bytes[..start], needle, 0))?
    } else {
        let q_lower = q.to_lowercase();
        let lower_after = full_text[end..].to_lowercase();
        if let Some(rel) = lower_after.find(&q_lower) {
            end + map_lowercase_offset(&full_text[end..], rel)
        } else {
            let lower_before = full_text[..start].to_lowercase();
            let rel = lower_before.find(&q_lower)?;
            map_lowercase_offset(&full_text[..start], rel)
        }
    };
    let mut page = (hit / BODY_DISPLAY_CAP) * BODY_DISPLAY_CAP;
    if page != 0 && !full_text.is_char_boundary(page) {
        page = full_text.floor_char_boundary(page);
    }
    Some(page)
}

fn map_lowercase_offset(src: &str, lower_offset: usize) -> usize {
    let mut cur = 0usize;
    for (idx, ch) in src.char_indices() {
        if cur >= lower_offset {
            return idx;
        }
        cur += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
    }
    src.len()
}

pub fn body_search_width(pane_width: f32) -> f32 {
    if current_density().is_touch() {
        if pane_width > 0.0 {
            (pane_width - 210.0).clamp(136.0, 220.0)
        } else {
            156.0
        }
    } else if pane_width > 0.0 && pane_width <= 460.0 {
        76.0
    } else if pane_width > 0.0 && pane_width < 520.0 {
        104.0
    } else {
        120.0
    }
}

fn body_search_next_page_btn(
    has_other_page: Memo<bool>,
    on_jump_next: impl Fn() + 'static,
) -> impl IntoElement {
    let langs = ui_langs();
    let tip = move || -> SharedString {
        let lang = ui_lang(langs);
        if has_other_page.get() {
            t(
                lang,
                "仅在当前 256 KB 分页内匹配；点击跳转到其它分页中的命中",
                "Matches current 256 KB page; click to jump to match in other pages",
            )
        } else {
            t(
                lang,
                "仅在当前 256 KB 分页内匹配（其它分页中暂无更多命中）",
                "Matches current 256 KB page (no matches in other pages)",
            )
        }
        .into()
    };
    view()
        .tooltip(
            ui_tooltip_box(
                ui_xs(tip)
                    .text_size(move || scaled_px(TEXT_SM))
                    .text_color(fg_primary()),
            )
            .disabled(|| current_density().is_touch()),
        )
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .px_1p5()
                .bg(status_warn_bg())
                .hover(|s| {
                    s.bg(move || {
                        if has_other_page.get() {
                            status_warn_bg_hover()
                        } else {
                            status_warn_bg()
                        }
                    })
                })
                .active(|s| s.bg(bg_control_active()))
                .disabled(move || !has_other_page.get())
                .border_color(status_warn_fg())
                .on_press(on_jump_next)
                .child(
                    ui_xs(tr("当前页 · 下一处", "Page · Next"))
                        .number_of_lines(1)
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(status_warn_fg()),
                ),
        )
}

pub fn body_search_view(
    signals: BodySearchSignals,
    is_paged: impl Fn() -> bool + Copy + 'static,
    has_other_page: Memo<bool>,
    on_jump_next: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let search = signals.search;
    let pane_width = signals.pane_width;
    let touch_jump_cb = on_jump_next.clone();
    when(
        move || current_density().is_touch(),
        move || {
            let jump_cb = touch_jump_cb.clone();
            ui_row()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    ui_row()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(move || scaled_px(TOUCH_SEARCH_H))
                        .px_3()
                        .gap_2()
                        .rounded_full()
                        .bg(touch_control_bg)
                        .items_center()
                        .child(glyph_px(15.0, || Glyph::Search, || color(fg_muted())))
                        .child(
                            detail_search_input(search, tr("搜索正文", "Search body"))
                                .flex_1()
                                .min_w(px(0.0))
                                .h_full()
                                .px_0()
                                .rounded(px(0.0))
                                .bg(AdaptiveColor::TRANSPARENT)
                                .border(px(0.0))
                                .focus(|s| s.border(px(0.0)))
                                .text_size(move || scaled_px(15.0)),
                        )
                        .child(when(
                            move || !search.get().trim().is_empty(),
                            move || {
                                detail_search_clear_chip(
                                    move || search.set(String::new()),
                                    move || body_search_hit_count(signals, &search.get()),
                                )
                            },
                        )),
                )
                .child(when(
                    move || !search.get().trim().is_empty() && is_paged(),
                    move || body_search_next_page_btn(has_other_page, jump_cb.clone()),
                ))
        },
    )
    .otherwise(move || {
        let jump_cb = on_jump_next.clone();
        ui_row()
            .gap_1()
            .child(
                detail_search_input(search, tr("搜索正文", "Search body"))
                    .w(move || px(body_search_width(pane_width.get())))
                    .px_1p5(),
            )
            .child(when(
                move || !search.get().trim().is_empty(),
                move || {
                    let jump_cb = jump_cb.clone();
                    ui_row()
                        .gap_1()
                        .child(when(is_paged, move || {
                            body_search_next_page_btn(has_other_page, jump_cb.clone())
                        }))
                        .child(detail_search_clear_chip(
                            move || search.set(String::new()),
                            move || body_search_hit_count(signals, &search.get()),
                        ))
                },
            ))
    })
}

pub fn body_search_empty_state(search: Signal<String>) -> impl IntoElement {
    ui_row_between()
        .px_3p5()
        .py_3()
        .bg(move || {
            if current_density().is_touch() {
                touch_grouped_cell_bg()
            } else {
                bg_code()
            }
        })
        .style_with(|s| {
            if current_density().is_touch() {
                s.px_4().rounded(px(RADIUS_GROUP_TOUCH))
            } else {
                s.border_t_1().border_t_color(border_subtle())
            }
        })
        .child(muted_line(tr(
            "当前正文无匹配内容",
            "No matching lines in body",
        )))
        .child(
            ui_button(ButtonVariant::Outline, ControlSize::Xs)
                .accessibility_label(tr_opt("清空搜索", "Clear search"))
                .on_press(move || search.set(String::new()))
                .child(control_text(tr("清空搜索", "Clear search")).text_color(fg_secondary())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_paged_match_offset_handles_ascii_wrap_and_unicode_char_boundary() {
        let mut full = "a".repeat(BODY_DISPLAY_CAP + 32);
        let match_pos = BODY_DISPLAY_CAP + 12;
        full.replace_range(match_pos..match_pos + 7, "VICANSO");
        let page0 = TextWindow {
            offset: 0,
            end: BODY_DISPLAY_CAP,
            total: full.len(),
        };
        assert_eq!(
            next_paged_match_offset(&full, page0, "vicanso"),
            Some(BODY_DISPLAY_CAP)
        );

        let page1 = TextWindow {
            offset: BODY_DISPLAY_CAP,
            end: full.len(),
            total: full.len(),
        };
        // Only match is inside current page [offset..end), so no other page match exists.
        assert_eq!(next_paged_match_offset(&full, page1, "vicanso"), None);

        // Put a Unicode match in page 0 while viewing page 1 -> wraps to page 0.
        let mut uni = "x".repeat(BODY_DISPLAY_CAP + 32);
        uni.replace_range(12..17, "Café");
        let page1_uni = TextWindow {
            offset: BODY_DISPLAY_CAP,
            end: uni.len(),
            total: uni.len(),
        };
        assert_eq!(next_paged_match_offset(&uni, page1_uni, "CAFÉ"), Some(0));
    }

    #[test]
    fn filter_code_body_lines_preserves_clean_syntax_and_original_line_numbers() {
        let json = concat!(
            "{\n",
            "  \"service\": \"gateway\",\n",
            "  \"primary\": \"https://api.vicanso.dev/v1\",\n",
            "  \"port\": 8443,\n",
            "  \"fallback\": \"auth.vicanso.dev\",\n",
            "  \"label\": \"Café VICANSO\"\n",
            "}"
        );

        let unfiltered = filter_code_body_lines(json, "   ");
        assert_eq!(unfiltered.hits, 0);
        assert_eq!(unfiltered.text, json);
        assert!(unfiltered.line_numbers.is_empty());

        let filtered = filter_code_body_lines(json, "vicanso");
        assert_eq!(filtered.hits, 3);
        assert_eq!(*filtered.line_numbers, vec![3, 5, 6]);
        assert_eq!(
            filtered.text,
            concat!(
                "  \"primary\": \"https://api.vicanso.dev/v1\",\n",
                "  \"fallback\": \"auth.vicanso.dev\",\n",
                "  \"label\": \"Café VICANSO\""
            )
        );
        assert!(!filtered.text.contains("[L"));
        assert_eq!(filtered.hits, present::filter_body_lines(json, "vicanso").0);

        let uni = filter_code_body_lines(json, "CAFÉ");
        assert_eq!(uni.hits, 1);
        assert_eq!(*uni.line_numbers, vec![6]);
        assert_eq!(uni.text, "  \"label\": \"Café VICANSO\"");

        let none = filter_code_body_lines(json, "missing.vicanso.dev");
        assert_eq!(none.hits, 0);
        assert!(none.text.is_empty());
        assert!(none.line_numbers.is_empty());

        let empty_src = filter_code_body_lines("", "vicanso");
        assert_eq!(empty_src.hits, 0);
        assert!(empty_src.text.is_empty());
        assert!(empty_src.line_numbers.is_empty());
    }
}
