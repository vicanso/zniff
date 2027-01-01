#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy)]
pub(crate) struct QuickKindItem {
    pub(crate) idx: u8,
    pub(crate) syntax: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) struct QuickKindGroup {
    pub(crate) title_zh: &'static str,
    pub(crate) title_en: &'static str,
    pub(crate) items: &'static [QuickKindItem],
}

const fn qi(idx: u8, syntax: &'static str) -> QuickKindItem {
    QuickKindItem { idx, syntax }
}

const fn qg(
    title_zh: &'static str,
    title_en: &'static str,
    items: &'static [QuickKindItem],
) -> QuickKindGroup {
    QuickKindGroup {
        title_zh,
        title_en,
        items,
    }
}

pub(crate) const QUICK_KIND_GROUPS: &[QuickKindGroup] = &[
    qg(
        "内容改写",
        "Content Rewrite",
        &[
            qi(0, "replace"),
            qi(11, "json"),
            qi(6, "header"),
            qi(7, "query"),
            qi(8, "cors"),
            qi(12, "no-cache"),
        ],
    ),
    qg(
        "映射与阻断",
        "Map & Block",
        &[
            qi(1, "map-remote"),
            qi(2, "map-local"),
            qi(18, "replay-har"),
            qi(13, "block"),
        ],
    ),
    qg(
        "断点与弱网",
        "Break & Network",
        &[
            qi(4, "break"),
            qi(5, "break-res"),
            qi(3, "delay"),
            qi(9, "throttle"),
        ],
    ),
    qg(
        "高级代理",
        "Advanced",
        &[
            qi(14, "resolve"),
            qi(16, "upstream"),
            qi(10, "cert"),
            qi(15, "webhook"),
            qi(17, "ws-replace"),
        ],
    ),
];

pub(crate) fn quick_kind_label(idx: u8) -> (&'static str, &'static str) {
    if idx % 19 == 15 {
        ("Webhook", "Webhook")
    } else {
        quick_kind(idx).label()
    }
}

fn quick_kind_syntax(idx: u8) -> &'static str {
    QUICK_KIND_GROUPS
        .iter()
        .flat_map(|g| g.items.iter())
        .find(|item| item.idx == idx)
        .map_or("", |item| item.syntax)
}

fn quick_kind_trigger(
    kind: Signal<u8>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    view()
        .h(px(CONTROL_H))
        .px_2()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap_1()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(accent_blue_border())
        .bg(accent_blue_soft())
        .hover(|s| s.bg(accent_blue_soft_hover()))
        .active(|s| s.bg(bg_control_active()))
        .transition_colors()
        .duration(move || motion_ms(MOTION_INSTANT_MS))
        .ease_out()
        .focus_visible(apply_focus_ring)
        .tooltip(label_tip_unless(open, "选择规则类型", "Select rule type"))
        .child(
            text(move || {
                let (zh, en) = quick_kind_label(kind.get());
                SharedString::from(t(ui_lang(langs), zh, en))
            })
            .number_of_lines(1)
            .text_size(px(TEXT_SM))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(accent_blue_text()),
        )
        .child(glyph_px(
            10.0,
            || Glyph::Chevron,
            || color(accent_blue_text()),
        ))
}

fn quick_kind_items(lang: Lang) -> Vec<SelectItem> {
    QUICK_KIND_GROUPS
        .iter()
        .flat_map(|group| {
            let title: SharedString = t(lang, group.title_zh, group.title_en).into();
            group.items.iter().map(move |item| {
                let (zh, en) = quick_kind_label(item.idx);
                SelectItem::new(item.idx.to_string(), t(lang, zh, en)).group(title.clone())
            })
        })
        .collect()
}

pub(crate) fn quick_kind_dropdown(draft: QuickRuleDraftSignals) -> impl IntoElement {
    let (kind, open, langs) = (draft.kind, signal(false), ui_langs());
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Always,
        move || open.set(false),
    );
    select()
        .items(move || quick_kind_items(ui_lang(langs)))
        .value(move || Some(SharedString::from(kind.get().to_string())))
        .open(move || Some(open.get()))
        .on_open_change(move |ev: &SelectEvent| {
            if let SelectEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .on_change(move |value: &Option<SharedString>| {
            if let Some(idx) = value.as_ref().and_then(|raw| raw.parse::<u8>().ok()) {
                switch_quick_kind(draft, idx);
            }
        })
        .cover(false)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .accessibility_label(tr_opt("选择规则类型", "Select rule type"))
        .popup_style(|s| {
            let nested = use_context::<InsideModalSurface>().is_some();
            ui_popup_style_for(s, Placement::Bottom, Align::Start, nested).w(px(276.0))
        })
        .popup_starting_style(|s| ui_popup_starting_style_for(s, Placement::Bottom, Align::Start))
        .popup_ending_style(|s| ui_popup_ending_style_for(s, Placement::Bottom, Align::Start))
        .list_style(|s| s.max_h(px(320.0)).p_1p5())
        .item_class("focus:bg-accent hover:bg-accent")
        .item_style(|s| {
            s.w_full()
                .h(px(26.0))
                .px_2()
                .rounded(px(RADIUS_MD))
                .flex_row()
                .items_center()
                .selected(|sel| sel.bg(accent_blue_soft()))
                .transition_colors()
                .duration(move || motion_ms(MOTION_INSTANT_MS))
                .ease_out()
        })
        .render_group(|g: &SelectGroup| ui_group_label(g.title.clone()).px_2().pt_1().pb_0p5())
        .render_item(move |entry: &SelectEntry| {
            let item_idx = entry.value.parse::<u8>().ok();
            let syntax = item_idx.map_or("", quick_kind_syntax);
            ui_row_between()
                .child(
                    text(entry.title.clone())
                        .text_size(px(TEXT_SM))
                        .font_weight(UI_WEIGHT_MEDIUM)
                        .text_color(move || {
                            ui_pick(
                                item_idx == Some(kind.get()),
                                accent_blue_text(),
                                fg_primary(),
                            )
                        }),
                )
                .child(ui_mono_xs(syntax).text_color(fg_muted()))
        })
        .trigger(quick_kind_trigger(kind, open, langs))
}

pub(crate) fn quick_var_menu(target: Signal<String>) -> impl IntoElement {
    const VARS: &[(&str, &str, &str, &str)] = &[
        ("{{ts_ms}}", "{{ts_ms}}", "毫秒时间戳", "ms epoch"),
        ("{{ts}}", "{{ts}}", "秒级时间戳", "s epoch"),
        ("{{uuid}}", "{{uuid}}", "随机 UUID", "UUID v4"),
        ("{{req.path}}", "{{req.path}}", "请求路径", "Request path"),
        ("{{req.body}}", "{{req.body}}", "请求正文", "Request body"),
        ("sha256", "{{sha256(req.body)}}", "正文摘要", "Body SHA-256"),
        (
            "hmac_sha256",
            r#"{{hmac_sha256("secret", req.body)}}"#,
            "HMAC 签名",
            "HMAC signature",
        ),
    ];
    let open = signal(false);
    let trigger = ui_toolbar_trigger(move || open.get())
        .h(move || scaled_chrome_px(CONTROL_H))
        .px_1p5()
        .gap_1()
        .tooltip(label_tip_unless(
            open,
            "插入动态模板变量",
            "Insert template variable",
        ))
        .child(
            ui_mono_xs("{{}}")
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(move || ui_pick(open.get(), accent_blue_text(), fg_muted())),
        )
        .child(glyph_px(10.0, || Glyph::Chevron, || color(fg_muted())));
    let list = ui_col()
        .w_full()
        .p_1p5()
        .gap_0p5()
        .children(VARS.iter().map(|&(label, snippet, desc_zh, desc_en)| {
            ui_menu_item_base()
                .h(move || scaled_px(26.0))
                .px_2()
                .justify_between()
                .on_select(move || {
                    target.update(|s| s.push_str(snippet));
                    open.set(false);
                })
                .child(ui_mono_xs(label).text_color(fg_primary()))
                .child(ui_muted_xs(tr(desc_zh, desc_en)))
        }));
    ui_menu(open, Placement::Bottom, Align::End)
        .offset(px(4.0))
        .trigger(trigger)
        .child(ui_menu_scroll_body(268.0, list))
}
