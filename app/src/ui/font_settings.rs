//! General Settings section for choosing curated font sets and UI / monospace font stacks.

#[allow(unused_imports)]
use super::*;

#[derive(Clone, Copy)]
struct FontChoice {
    value: &'static str,
    zh: &'static str,
    en: &'static str,
}

#[derive(Clone, Copy)]
struct FontDraftState {
    font: MonoFont,
    bound: Signal<String>,
    draft: Signal<String>,
    dirty: Signal<bool>,
    edited_rev: Signal<u64>,
    timer: Stored<Option<Spawned<()>>>,
}

const fn choice(value: &'static str, zh: &'static str, en: &'static str) -> FontChoice {
    FontChoice { value, zh, en }
}

const UI_FONT_CHOICES: &[FontChoice] = &[
    choice("", "跟随字体集", "Follow font set"),
    choice(UI_SENTINEL_SYSTEM, "系统默认", "System default"),
    choice("Inter", "Inter", "Inter"),
    choice("PingFang SC", "苹方（PingFang SC）", "PingFang SC"),
    choice("SF Pro Text", "SF Pro Text", "SF Pro Text"),
    choice("Helvetica Neue", "Helvetica Neue", "Helvetica Neue"),
    choice("Microsoft YaHei UI", "微软雅黑 UI", "Microsoft YaHei UI"),
    choice(
        "Noto Sans CJK SC",
        "思源黑体（Noto Sans CJK SC）",
        "Noto Sans CJK SC",
    ),
    choice("Georgia", "Georgia（衬线）", "Georgia (Serif)"),
];

const MONO_FONT_CHOICES: &[FontChoice] = &[
    choice("", "跟随字体集", "Follow font set"),
    choice(
        MONO_SENTINEL_BUNDLED,
        "JetBrains Mono NL（内置）",
        "JetBrains Mono NL (Bundled)",
    ),
    choice(MONO_SENTINEL_SYSTEM, "系统等宽", "System monospace"),
    choice("SF Mono", "SF Mono", "SF Mono"),
    choice("Menlo", "Menlo", "Menlo"),
    choice("Fira Code", "Fira Code", "Fira Code"),
    choice("Cascadia Mono", "Cascadia Mono", "Cascadia Mono"),
    choice(
        "Sarasa Mono SC",
        "更纱黑体等宽（Sarasa Mono SC）",
        "Sarasa Mono SC",
    ),
    choice("Consolas", "Consolas", "Consolas"),
    choice("Monaco", "Monaco", "Monaco"),
];

fn font_preset_meta(
    preset: config::FontPreset,
) -> (&'static str, &'static str, &'static str, &'static str) {
    match preset {
        config::FontPreset::Default => (
            "默认",
            "Default",
            "系统界面字体 + 内置 JetBrains Mono NL（无连字）",
            "System UI font + bundled JetBrains Mono NL (no ligatures)",
        ),
        config::FontPreset::System => (
            "系统原生",
            "System",
            "全部使用操作系统原生界面与等宽字体",
            "Native OS UI and monospaced fonts everywhere",
        ),
        config::FontPreset::ModernSans => (
            "现代无衬线",
            "Modern Sans",
            "Inter 现代无衬线界面 + 内置 JetBrains Mono NL",
            "Inter modern sans UI + bundled JetBrains Mono NL",
        ),
        config::FontPreset::Developer => (
            "开发者",
            "Developer",
            "Inter / 系统界面 + Fira Code / JetBrains Mono NL 代码栈",
            "Inter UI + Fira Code / JetBrains Mono NL developer stack",
        ),
        config::FontPreset::CjkReading => (
            "中文阅读",
            "CJK Reading",
            "苹方 / 思源黑体中文优先 + 更纱黑体等宽 / JetBrains Mono NL",
            "PingFang / Noto Sans CJK UI + Sarasa Mono / JetBrains Mono NL",
        ),
        config::FontPreset::Classic => (
            "经典衬线",
            "Classic",
            "Georgia / 宋体衬线界面 + Menlo / Consolas 经典等宽",
            "Georgia / serif UI + Menlo / Consolas classic monospace",
        ),
    }
}

fn find_choice_title(choices: &[FontChoice], current: &str, lang: Lang) -> &'static str {
    let trimmed = config::sanitize_font_family(current);
    if trimmed.is_empty() {
        return t(lang, choices[0].zh, choices[0].en);
    }
    choices
        .iter()
        .skip(1)
        .find(|c| c.value.eq_ignore_ascii_case(&trimmed))
        .map_or_else(|| t(lang, "自定义", "Custom"), |c| t(lang, c.zh, c.en))
}

fn matching_choice_value(choices: &[FontChoice], current: &str) -> Option<SharedString> {
    let trimmed = config::sanitize_font_family(current);
    if trimmed.is_empty() {
        return Some(SharedString::from(""));
    }
    choices
        .iter()
        .skip(1)
        .find(|c| c.value.eq_ignore_ascii_case(&trimmed))
        .map(|c| SharedString::from(c.value))
}

#[derive(Clone, Copy)]
struct FontRowMeta {
    title: (&'static str, &'static str),
    select_a11y: (&'static str, &'static str),
    input_a11y: (&'static str, &'static str),
    placeholder: (&'static str, &'static str),
}

/// Settings -> General font set picker, UI/Mono font selectors, custom stack inputs, and preview.
pub(crate) fn settings_font_section(controls: Arc<Controls>) -> impl IntoElement {
    let (font, langs, ui_controls, mono_controls) =
        (mono_font(), ui_langs(), controls.clone(), controls.clone());

    ui_col()
        .w_full()
        .px_1()
        .py_0p5()
        .gap_2p5()
        .child(font_section_header(font, controls.clone()))
        .child(preset_pills_row(font, controls))
        .child(ui_muted_xs(move || -> SharedString {
            let (_, _, zh, en) = font_preset_meta(font.preset.get());
            t(ui_lang(langs), zh, en).into()
        }))
        .child(font_override_row(
            font,
            FontRowMeta {
                title: ("界面字体", "UI Font"),
                select_a11y: ("选择界面字体", "Select UI font"),
                input_a11y: ("自定义界面字体或字体栈", "Custom UI font or font stack"),
                placeholder: (
                    "字体名或回退栈，如 Inter, PingFang SC",
                    "Font or fallback stack, e.g. Inter, sans-serif",
                ),
            },
            UI_FONT_CHOICES,
            font.ui_font,
            move |val| set_ui_font(&ui_controls, val),
        ))
        .child(font_override_row(
            font,
            FontRowMeta {
                title: ("等宽字体", "Mono Font"),
                select_a11y: ("选择等宽字体", "Select monospace font"),
                input_a11y: (
                    "自定义等宽字体或字体栈",
                    "Custom monospace font or font stack",
                ),
                placeholder: (
                    "字体名或回退栈，如 Fira Code, Menlo",
                    "Font or fallback stack, e.g. Fira Code, Menlo",
                ),
            },
            MONO_FONT_CHOICES,
            font.mono_font,
            move |val| set_mono_font(&mono_controls, val),
        ))
        .child(font_live_preview(font))
}

fn font_section_header(font: MonoFont, controls: Arc<Controls>) -> impl IntoElement {
    let is_default = move || {
        font.preset.get() == config::FontPreset::Default
            && font.ui_font.get().is_empty()
            && font.mono_font.get().is_empty()
            && !font.system.get()
    };
    let is_custom = move || !font.ui_font.get().is_empty() || !font.mono_font.get().is_empty();

    ui_row_between()
        .child(
            ui_row()
                .gap_1p5()
                .child(control_text(tr("字体集", "Font Set")).text_color(fg_secondary()))
                .child(when(is_custom, || {
                    ui_badge(tr("已自定义", "Customized"), BadgeTone::Accent)
                        .border_1()
                        .border_color(accent_blue_border())
                })),
        )
        .child(
            ui_button(ButtonVariant::Secondary, ControlSize::Xs)
                .border_1()
                .border_color(border_control())
                .disabled(is_default)
                .accessibility_label(tr_opt("恢复默认字体", "Reset font settings"))
                .on_press(move || reset_font_prefs(&controls))
                .child(
                    compact_control_text(tr("恢复默认", "Reset"), TEXT_XS)
                        .text_color(fg_secondary()),
                ),
        )
}

fn preset_pills_row(font: MonoFont, controls: Arc<Controls>) -> impl IntoElement {
    config::FontPreset::ALL.into_iter().fold(
        radio_group()
            .axis(Some(Axis::Horizontal))
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .accessibility_label(tr_opt("选择字体集", "Select font set")),
        |group, preset| {
            let (zh, en, _, _) = font_preset_meta(preset);
            let click_controls = controls.clone();
            group.child(ui_radio_pill(
                tr(zh, en),
                move || font.preset.get() == preset,
                move || apply_font_preset(&click_controls, preset),
            ))
        },
    )
}

fn font_override_row(
    font: MonoFont,
    meta: FontRowMeta,
    choices: &'static [FontChoice],
    bound: Signal<String>,
    on_commit: impl Fn(&str) + Clone + 'static,
) -> impl IntoElement {
    let state = FontDraftState {
        font,
        bound,
        draft: signal(bound.get_untracked()),
        dirty: signal(false),
        edited_rev: signal(font.revision.get_untracked()),
        timer: stored(None::<Spawned<()>>),
    };
    effect(move || {
        let external = state.bound.get();
        state.timer.replace(None);
        untracked(|| {
            state.dirty.set(false);
            if state.draft.get_untracked() != external {
                state.draft.set(external);
            }
        });
    });

    ui_col()
        .w_full()
        .gap_1()
        .child(
            ui_xs(tr(meta.title.0, meta.title.1))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg_muted()),
        )
        .child(
            ui_row()
                .w_full()
                .flex_wrap()
                .gap_2()
                .child(font_choice_select(
                    state,
                    meta.select_a11y,
                    choices,
                    on_commit.clone(),
                ))
                .child(font_override_input(
                    state,
                    meta.input_a11y,
                    meta.placeholder,
                    on_commit,
                )),
        )
}

fn font_select_trigger(
    choices: &'static [FontChoice],
    bound: Signal<String>,
    open: Signal<bool>,
    langs: Signal<Option<Lang>>,
) -> View {
    ui_control_trigger(move || open.get())
        .w(px(176.0))
        .h(move || scaled_px(CONTROL_H))
        .justify_between()
        .child(
            ui_sm_text(move || -> SharedString {
                find_choice_title(choices, &bound.get(), ui_lang(langs)).into()
            })
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .text_overflow(EllipsizeMode::Tail)
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(fg_primary()),
        )
        .child(glyph_px(10.0, || Glyph::Chevron, || color(fg_muted())))
}

fn font_choice_select(
    state: FontDraftState,
    select_a11y: (&'static str, &'static str),
    choices: &'static [FontChoice],
    on_commit: impl Fn(&str) + 'static,
) -> impl IntoElement {
    let (langs, open) = (ui_langs(), signal(false));
    bind_escape_while(
        move || open.get(),
        nsh_core::keymap::When::Always,
        move || open.set(false),
    );

    select()
        .items(move || -> Vec<SelectItem> {
            let lang = ui_lang(langs);
            choices
                .iter()
                .map(|c| {
                    SelectItem::new(c.value, t(lang, c.zh, c.en)).keywords([c.zh, c.en, c.value])
                })
                .collect()
        })
        .value(move || matching_choice_value(choices, &state.bound.get()))
        .open(move || Some(open.get()))
        .searchable(true)
        .search_placeholder(tr_opt("过滤字体…", "Filter fonts…"))
        .search_accessibility_label(tr_opt(select_a11y.0, select_a11y.1))
        .search_style(|s| {
            s.w_full()
                .h(px(26.0))
                .px_2()
                .text_size(scaled_px(TEXT_XS))
                .text_color(fg_primary())
                .placeholder_color(fg_muted())
                .border_b_1()
                .border_b_color(border_subtle())
        })
        .empty(
            ui_muted_xs(tr("无匹配字体", "No matching fonts"))
                .px_2()
                .py_1p5(),
        )
        .on_open_change(move |ev: &SelectEvent| {
            if let SelectEvent::OpenChange(next, _) = ev {
                open.set(*next);
            }
        })
        .on_change(move |value: &Option<SharedString>| {
            if let Some(raw) = value.as_ref() {
                state.timer.replace(None);
                state.dirty.set(false);
                state.draft.set(raw.to_string());
                on_commit(raw.as_ref());
            }
        })
        .cover(false)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .accessibility_label(tr_opt(select_a11y.0, select_a11y.1))
        .popup_style(|s| {
            let nested = use_context::<InsideModalSurface>().is_some();
            ui_popup_style_for(s, Placement::Bottom, Align::Start, nested).w(px(236.0))
        })
        .popup_starting_style(|s| ui_popup_starting_style_for(s, Placement::Bottom, Align::Start))
        .popup_ending_style(|s| ui_popup_ending_style_for(s, Placement::Bottom, Align::Start))
        .list_style(|s| s.max_h(px(260.0)).p_1p5())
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
        .render_item(move |entry: &SelectEntry| {
            let val = entry.value.clone();
            let active =
                move || matching_choice_value(choices, &state.bound.get()).as_ref() == Some(&val);
            ui_row_between().child(
                ui_sm_text(entry.title.clone())
                    .number_of_lines(1)
                    .font_weight(UI_WEIGHT_MEDIUM)
                    .text_color(move || ui_pick(active(), accent_blue_text(), fg_primary())),
            )
        })
        .trigger(font_select_trigger(choices, state.bound, open, langs))
}

fn commit_and_sync_draft(state: FontDraftState, text_val: &str, on_commit: &impl Fn(&str)) {
    state.dirty.set(false);
    on_commit(text_val);
    let synced = state.bound.get_untracked();
    if state.draft.get_untracked() != synced {
        state.draft.set(synced);
    }
}

fn font_override_input(
    state: FontDraftState,
    input_a11y: (&'static str, &'static str),
    placeholder_pair: (&'static str, &'static str),
    on_commit: impl Fn(&str) + Clone + 'static,
) -> impl IntoElement {
    let (commit_debounce, commit_submit, commit_blur) =
        (on_commit.clone(), on_commit.clone(), on_commit);

    ui_text_input(
        state.draft,
        tr(input_a11y.0, input_a11y.1),
        tr(placeholder_pair.0, placeholder_pair.1),
        move |text_val| {
            let owned = text_val.to_string();
            let rev = state.font.revision.get_untracked();
            state.edited_rev.set(rev);
            state.dirty.set(true);
            state.draft.set(owned.clone());
            let commit_task = commit_debounce.clone();
            state
                .timer
                .replace(Some(set_timeout(Duration::from_millis(350), move || {
                    if state.font.revision.get_untracked() == rev && state.dirty.get_untracked() {
                        state.dirty.set(false);
                        commit_task(&owned);
                    }
                })));
        },
    )
    .flex_1()
    .min_w(px(140.0))
    .h(px(CONTROL_H))
    .on_submit(move |text_val: &str| {
        state.timer.replace(None);
        commit_and_sync_draft(state, text_val, &commit_submit);
    })
    .on_blur(move || {
        state.timer.replace(None);
        if state.dirty.get_untracked()
            && state.edited_rev.get_untracked() == state.font.revision.get_untracked()
        {
            let current = state.draft.get_untracked();
            commit_and_sync_draft(state, &current, &commit_blur);
        }
    })
}

fn font_live_preview(font: MonoFont) -> impl IntoElement {
    let langs = ui_langs();
    ui_col()
        .w_full()
        .p_2p5()
        .gap_1()
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(border_subtle())
        .bg(bg_code())
        .child(ui_muted_xs(tr("实时预览", "Live Preview")).font_weight(FontWeight::SEMIBOLD))
        .child(
            ui_sm_text(tr(
                "界面示例：zniff 抓包面板 · 中文与 English 排版 0123456789",
                "UI sample: zniff Inspector · Clean typography & 中文 0123456789",
            ))
            .text_color(fg_primary()),
        )
        .child(
            ui_xs("GET https://api.vicanso.dev/v1/items?limit=20 -> 200 OK · 42 ms != ===")
                .text_color(accent_blue_text()),
        )
        .child(ui_muted_xs(move || -> SharedString {
            let lang = ui_lang(langs);
            let sys = t(lang, "系统默认", "System");
            let ui_name = resolve_ui_family(font.preset.get(), &font.ui_font.get(), lang);
            let mono_name = resolve_mono_family(
                font.preset.get(),
                font.system.get(),
                &font.mono_font.get(),
                font.bundled.get(),
                lang,
            );
            let (u, m) = (
                ui_name.as_deref().unwrap_or(sys),
                mono_name.as_deref().unwrap_or(sys),
            );
            match lang {
                Lang::Zh => format!("生效栈：界面 [{u}] · 等宽 [{m}]").into(),
                Lang::En => format!("Active: UI [{u}] · Mono [{m}]").into(),
            }
        }))
}
