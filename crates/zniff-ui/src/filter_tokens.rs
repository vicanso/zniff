#[allow(unused_imports)]
use crate::prelude::*;

pub const JSON_ALIASES: &[&str] = &["type:json", "ct:json"];
pub const FAIL_ALIASES: &[&str] = &["失败", "fail", "err", "error"];
pub const ERR_ALIASES: &[&str] = &[
    "status:4xx|5xx|err",
    "status:4xx,5xx,err",
    "4xx|5xx|err",
    "4xx,5xx,err",
];
pub const PIN_ALIASES: &[&str] = &["pin:"];
pub const SLOW_ALIASES: &[&str] = &["slow:"];

/// Shared quick-filter chip definition used by Desktop/Web and Mobile filter sheets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickFilterPreset {
    pub zh: &'static str,
    pub en: &'static str,
    pub token: &'static str,
    pub aliases: &'static [&'static str],
}

pub const QUICK_FILTER_PRESETS: &[QuickFilterPreset] = &[
    QuickFilterPreset {
        zh: "JSON",
        en: "JSON",
        token: "type:json",
        aliases: JSON_ALIASES,
    },
    QuickFilterPreset {
        zh: "出错",
        en: "Errors",
        token: "status:4xx|5xx|err",
        aliases: ERR_ALIASES,
    },
    QuickFilterPreset {
        zh: "星标",
        en: "Starred",
        token: "pin:",
        aliases: PIN_ALIASES,
    },
    QuickFilterPreset {
        zh: "慢请求",
        en: "Slow",
        token: "slow:",
        aliases: SLOW_ALIASES,
    },
];

fn filter_token_toggle(
    filter: Signal<String>,
    zh: &'static str,
    en: &'static str,
    token: &'static str,
    aliases: &'static [&'static str],
    compact: bool,
) -> impl IntoElement {
    let is_active = computed(move || filter_has_token(&filter.get(), aliases));
    let base = toggle()
        .pressed(move || is_active.get())
        .h(move || {
            if compact || current_density().is_touch() {
                control_height_px(ControlSize::Xs)
            } else {
                control_height_px(ControlSize::Sm)
            }
        })
        .hit_slop(move || {
            if compact {
                EdgeInsets::default()
            } else {
                touch_hit_slop(control_height_px(ControlSize::Xs).0, None)
            }
        })
        .rounded(px(ui_pick(compact, RADIUS_SM, RADIUS_MD)))
        .style_with(move |s| {
            if !compact && current_density().is_touch() {
                s.rounded_full().border(px(0.0))
            } else {
                s.border_1()
            }
        })
        .border_color(move || ui_pick(is_active.get(), accent_blue_border(), border_control()))
        .bg(move || ui_pick(is_active.get(), accent_blue_soft(), bg_control()))
        .hover(|style| {
            style.bg(move || {
                ui_pick(
                    is_active.get(),
                    accent_blue_soft_hover(),
                    bg_control_hover(),
                )
            })
        })
        .active(|style| style.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .accessibility_label(tr_opt(zh, en))
        .on_change(move |_: &bool| filter.set(toggle_filter_chip(&filter.get(), token, aliases)));
    let sized = if compact {
        base.px(px(5.0)).flex_row().items_center().gap(px(3.0))
    } else {
        base.px_2p5()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1p5()
    };
    let dot = px(ui_pick(compact, 4.0, 5.0));
    let label = if compact {
        compact_control_text(tr(zh, en), TEXT_XS)
    } else {
        text(tr(zh, en))
            .number_of_lines(1)
            .text_size(move || scaled_px(TEXT_SM))
    };
    sized
        .child(
            view()
                .w(dot)
                .h(dot)
                .rounded_full()
                .bg(move || ui_pick(is_active.get(), accent_blue(), fg_muted())),
        )
        .child(
            label.text_color(move || ui_pick(is_active.get(), accent_blue_text(), fg_secondary())),
        )
}

pub fn filter_chip(
    filter: Signal<String>,
    zh: &'static str,
    en: &'static str,
    token: &'static str,
    aliases: &'static [&'static str],
) -> impl IntoElement {
    filter_token_toggle(filter, zh, en, token, aliases, false)
}

#[allow(clippy::too_many_arguments)]
pub fn drawer_quick_chip(
    filter: Signal<String>,
    zh: &'static str,
    en: &'static str,
    token: &'static str,
    aliases: &'static [&'static str],
    tip_zh: &'static str,
    tip_en: &'static str,
) -> impl IntoElement {
    view()
        .tooltip(label_tip(tip_zh, tip_en))
        .child(filter_token_toggle(filter, zh, en, token, aliases, true))
}

pub fn filter_has_token(filter: &str, aliases: &[&str]) -> bool {
    let normalized = zniff_core::session::normalize_filter_pipes(filter);
    normalized.split_whitespace().any(|part| {
        let lower = part.to_ascii_lowercase();
        aliases.iter().any(|alias| lower == *alias)
    })
}

/// Adds `token` as its own word, or removes every alias of that chip.
pub fn toggle_filter_chip(filter: &str, token: &str, aliases: &[&str]) -> String {
    let normalized = zniff_core::session::normalize_filter_pipes(filter);
    let mut kept = Vec::new();
    let mut found = false;
    for part in normalized.split_whitespace() {
        let lower = part.to_ascii_lowercase();
        if aliases.iter().any(|alias| lower == *alias) {
            found = true;
            continue;
        }
        kept.push(part.to_string());
    }
    if !found {
        kept.push(token.to_string());
    }
    kept.join(" ")
}

pub fn split_ui_or_items(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for item in text
        .split(|ch: char| ch == '|' || ch == ',' || ch.is_whitespace())
        .map(str::trim)
        .filter(|item| !item.is_empty())
    {
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(item))
        {
            out.push(item.to_string());
        }
    }
    out
}

fn collect_or_items(
    filter: &str,
    mut match_rest: impl FnMut(&str, &str, &mut Vec<String>),
) -> String {
    let normalized = zniff_core::session::normalize_filter_pipes(filter);
    let mut items = Vec::new();
    for token in normalized.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        match_rest(token, &lower, &mut items);
    }
    items.join(" | ")
}

fn push_unique_or_parts(rest: &str, items: &mut Vec<String>) {
    for part in split_ui_or_items(rest) {
        if !items
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&part))
        {
            items.push(part);
        }
    }
}

fn replace_or_items(
    filter: &str,
    canonical_prefix: &str,
    prepend_when_absent: bool,
    items: Vec<String>,
    mut is_match: impl FnMut(&str) -> bool,
) -> String {
    let normalized = zniff_core::session::normalize_filter_pipes(filter);
    let mut out = Vec::new();
    let mut inserted = false;
    for token in normalized.split_whitespace() {
        let lower = token.to_ascii_lowercase();
        if is_match(&lower) {
            if !inserted && !items.is_empty() {
                out.push(format!("{canonical_prefix}:{}", items.join("|")));
                inserted = true;
            }
            continue;
        }
        out.push(token.to_string());
    }
    if !inserted && !items.is_empty() {
        let replacement = format!("{canonical_prefix}:{}", items.join("|"));
        if prepend_when_absent {
            out.insert(0, replacement);
        } else {
            out.push(replacement);
        }
    }
    out.join(" ")
}

fn is_exclude_token(lower: &str) -> bool {
    lower.starts_with("mute:")
        || lower
            .strip_prefix('-')
            .is_some_and(|rest| !rest.is_empty() && !rest.contains(':'))
}

fn app_prefix_len(lower: &str) -> Option<usize> {
    ["app:", "proc:", "ip:", "client:"]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))
        .map(str::len)
}

pub fn extract_host_or(filter: &str) -> String {
    collect_or_items(filter, |_, lower, items| {
        if let Some(rest) = lower
            .strip_prefix("host:")
            .or_else(|| lower.strip_prefix("domain:"))
        {
            push_unique_or_parts(rest, items);
        }
    })
}

pub fn set_host_or(filter: &str, input: &str) -> String {
    replace_or_items(filter, "host", true, split_ui_or_items(input), |lower| {
        lower.starts_with("host:") || lower.starts_with("domain:")
    })
}

pub fn extract_path_or(filter: &str) -> String {
    collect_or_items(filter, |_, lower, items| {
        if let Some(rest) = lower.strip_prefix("path:") {
            push_unique_or_parts(rest, items);
        }
    })
}

pub fn set_path_or(filter: &str, input: &str) -> String {
    replace_or_items(filter, "path", false, split_ui_or_items(input), |lower| {
        lower.starts_with("path:")
    })
}

pub fn extract_exclude_or(filter: &str) -> String {
    collect_or_items(filter, |_, lower, items| {
        let rest = lower.strip_prefix("mute:").or_else(|| {
            lower
                .strip_prefix('-')
                .filter(|rest| !rest.is_empty() && !rest.contains(':'))
        });
        if let Some(rest) = rest {
            push_unique_or_parts(rest, items);
        }
    })
}

pub fn set_exclude_or(filter: &str, input: &str) -> String {
    let items: Vec<String> = split_ui_or_items(input)
        .into_iter()
        .map(|item| {
            item.strip_prefix("mute:")
                .or_else(|| item.strip_prefix('-'))
                .unwrap_or(&item)
                .to_string()
        })
        .filter(|item| !item.is_empty())
        .collect();
    replace_or_items(filter, "mute", false, items, is_exclude_token)
}

pub fn extract_app_or(filter: &str) -> String {
    collect_or_items(filter, |token, lower, items| {
        if let Some(prefix_len) = app_prefix_len(lower) {
            push_unique_or_parts(&token[prefix_len..], items);
        }
    })
}

pub fn set_app_or(filter: &str, input: &str) -> String {
    replace_or_items(filter, "app", false, split_ui_or_items(input), |lower| {
        app_prefix_len(lower).is_some()
    })
}

fn toggle_list_value(items: &mut Vec<String>, target: &str) -> bool {
    if let Some(pos) = items
        .iter()
        .position(|item| item.eq_ignore_ascii_case(target))
    {
        items.remove(pos);
        false
    } else {
        items.push(target.to_string());
        true
    }
}

fn strip_facet_conflicts(
    filter: String,
    extract: fn(&str) -> String,
    set: fn(&str, &str) -> String,
    needles: &[&str],
) -> String {
    let mut items = split_ui_or_items(&extract(&filter));
    let before = items.len();
    items.retain(|item| !needles.iter().any(|n| item.eq_ignore_ascii_case(n)));
    if items.len() == before {
        filter
    } else {
        set(&filter, &items.join(" | "))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedFacetFilter {
    hosts: Vec<String>,
    apps: Vec<String>,
    excludes: Vec<String>,
}

impl ParsedFacetFilter {
    pub fn parse(filter: &str) -> Self {
        let mut parsed = Self::default();
        if filter.trim().is_empty() {
            return parsed;
        }
        let normalized = zniff_core::session::normalize_filter_pipes(filter);
        for token in normalized.split_whitespace() {
            let lower = token.to_ascii_lowercase();
            if let Some(rest) = lower
                .strip_prefix("host:")
                .or_else(|| lower.strip_prefix("domain:"))
            {
                push_unique_or_parts(rest, &mut parsed.hosts);
            } else if let Some(prefix_len) = app_prefix_len(&lower) {
                push_unique_or_parts(&token[prefix_len..], &mut parsed.apps);
            } else if let Some(rest) = lower.strip_prefix("mute:").or_else(|| {
                lower
                    .strip_prefix('-')
                    .filter(|rest| !rest.is_empty() && !rest.contains(':'))
            }) {
                push_unique_or_parts(rest, &mut parsed.excludes);
            }
        }
        for v in [&mut parsed.hosts, &mut parsed.apps, &mut parsed.excludes] {
            for s in v.iter_mut() {
                s.make_ascii_lowercase();
            }
            v.sort_unstable();
            v.dedup();
        }
        parsed
    }

    pub fn host_active(&self, host: &str) -> bool {
        self.hosts
            .iter()
            .any(|item| item.eq_ignore_ascii_case(host))
    }

    pub fn root_domain_active(&self, root: &str) -> bool {
        self.hosts.iter().any(|item| {
            item.eq_ignore_ascii_case(root)
                || (item.len() == root.len() + 2
                    && item.starts_with("*.")
                    && item[2..].eq_ignore_ascii_case(root))
        })
    }

    pub fn app_active(&self, app_token: &str) -> bool {
        self.apps
            .iter()
            .any(|item| item.eq_ignore_ascii_case(app_token))
    }

    pub fn mute_active(&self, token: &str) -> bool {
        self.excludes
            .iter()
            .any(|item| item.eq_ignore_ascii_case(token))
    }
}

pub fn host_facet_active(filter: &str, host: &str) -> bool {
    split_ui_or_items(&extract_host_or(filter))
        .iter()
        .any(|item| item.eq_ignore_ascii_case(host))
}

pub fn toggle_host_facet(filter: &str, host: &str) -> String {
    let mut items = split_ui_or_items(&extract_host_or(filter));
    let added = toggle_list_value(&mut items, host);
    let next = set_host_or(filter, &items.join(" | "));
    if added {
        strip_facet_conflicts(next, extract_exclude_or, set_exclude_or, &[host])
    } else {
        next
    }
}

pub fn root_domain_facet_active(filter: &str, root: &str) -> bool {
    let wild = format!("*.{root}");
    let items = split_ui_or_items(&extract_host_or(filter));
    items.iter().any(|item| item.eq_ignore_ascii_case(&wild))
        || items.iter().any(|item| item.eq_ignore_ascii_case(root))
}

pub fn toggle_root_domain_facet(filter: &str, root: &str) -> String {
    let wild = format!("*.{root}");
    let mut items = split_ui_or_items(&extract_host_or(filter));
    let had_any = items
        .iter()
        .any(|item| item.eq_ignore_ascii_case(&wild) || item.eq_ignore_ascii_case(root));
    if had_any {
        items.retain(|item| !item.eq_ignore_ascii_case(&wild) && !item.eq_ignore_ascii_case(root));
        set_host_or(filter, &items.join(" | "))
    } else {
        items.push(wild.clone());
        items.push(root.to_string());
        let next = set_host_or(filter, &items.join(" | "));
        strip_facet_conflicts(next, extract_exclude_or, set_exclude_or, &[root, &wild])
    }
}

pub fn app_facet_active(filter: &str, app_token: &str) -> bool {
    split_ui_or_items(&extract_app_or(filter))
        .iter()
        .any(|item| item.eq_ignore_ascii_case(app_token))
}

pub fn toggle_app_facet(filter: &str, app_token: &str) -> String {
    let mut items = split_ui_or_items(&extract_app_or(filter));
    toggle_list_value(&mut items, app_token);
    set_app_or(filter, &items.join(" | "))
}

pub fn mute_facet_active(filter: &str, token: &str) -> bool {
    split_ui_or_items(&extract_exclude_or(filter))
        .iter()
        .any(|item| item.eq_ignore_ascii_case(token))
}

pub fn toggle_mute_facet(filter: &str, token: &str) -> String {
    let mut items = split_ui_or_items(&extract_exclude_or(filter));
    let added = toggle_list_value(&mut items, token);
    let next = set_exclude_or(filter, &items.join(" | "));
    if added {
        let wild = format!("*.{token}");
        strip_facet_conflicts(next, extract_host_or, set_host_or, &[token, &wild])
    } else {
        next
    }
}

pub fn side_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
) -> impl IntoElement {
    focused_input(value, placeholder, height, multiline, on_change, None)
}

pub fn submit_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    on_change: impl Fn(&str) + 'static,
    on_submit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    styled_input_box(value, placeholder, height, false, on_change).on_submit(on_submit)
}

pub fn focused_input(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
    focus: Option<ElementRef>,
) -> impl IntoElement {
    let field = styled_input_box(value, placeholder, height, multiline, on_change);
    match focus {
        Some(focus) => field.element_ref(&focus),
        None => field,
    }
}

fn styled_input_box(
    value: Signal<String>,
    placeholder: impl IntoReactive<String> + 'static,
    height: f32,
    multiline: bool,
    on_change: impl Fn(&str) + 'static,
) -> nsh_base::Input {
    let placeholder_rx = placeholder.into_reactive();
    let label_rx = placeholder_rx.clone();
    ui_text_input_sized(
        value,
        move || SharedString::from(label_rx.get()),
        placeholder_rx,
        height,
        multiline,
        on_change,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_facet_filter_matches_host_root_app_and_mute_tokens() {
        let f1 = "host:api.vicanso.dev|*.vicanso.dev app:curl -ads.vicanso.dev mute:tracker.vicanso.dev status:200";
        let f2 = "host:api.vicanso.dev|*.vicanso.dev app:curl -ads.vicanso.dev mute:tracker.vicanso.dev status:500";
        let p1 = ParsedFacetFilter::parse(f1);
        let p2 = ParsedFacetFilter::parse(f2);
        // Unrelated non-facet filters keep ParsedFacetFilter identical for Memo deduplication.
        assert_eq!(p1, p2);

        assert_eq!(
            p1.host_active("API.VICANSO.DEV"),
            host_facet_active(f1, "API.VICANSO.DEV")
        );
        assert!(p1.host_active("api.vicanso.dev"));
        assert!(!p1.host_active("other.vicanso.dev"));

        assert_eq!(
            p1.root_domain_active("vicanso.dev"),
            root_domain_facet_active(f1, "vicanso.dev")
        );
        assert!(p1.root_domain_active("vicanso.dev"));
        assert!(!p1.root_domain_active("example.org"));

        assert_eq!(p1.app_active("CURL"), app_facet_active(f1, "CURL"));
        assert_eq!(
            p1.mute_active("tracker.vicanso.dev"),
            mute_facet_active(f1, "tracker.vicanso.dev")
        );
        assert_eq!(
            p1.mute_active("ads.vicanso.dev"),
            mute_facet_active(f1, "ads.vicanso.dev")
        );
    }
}
