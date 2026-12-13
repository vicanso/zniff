//! Cross-platform UI and monospaced font resolution and reactive preferences.

use crate::prelude::*;

pub const UI_SENTINEL_SYSTEM: &str = "system";
pub const MONO_SENTINEL_BUNDLED: &str = "bundled";
pub const MONO_SENTINEL_SYSTEM: &str = "system";

#[derive(Clone, Copy)]
pub struct MonoFont {
    pub preset: Signal<config::FontPreset>,
    pub ui_font: Signal<String>,
    pub mono_font: Signal<String>,
    /// True draws mono text in the system's monospaced font when preset is `Default`.
    pub system: Signal<bool>,
    /// Bumped whenever a preset/reset transition supersedes pending input drafts.
    pub revision: Signal<u64>,
    /// The bundled family name, `None` until registered (or when it failed).
    pub bundled: Signal<Option<SharedString>>,
}

pub fn mono(content: impl IntoReactive<SharedString>) -> Text {
    text(content).font_family(move || theme().font_mono.clone().unwrap_or_else(|| "Menlo".into()))
}

pub fn effective_system_mono(
    preset: config::FontPreset,
    mono_override: &str,
    legacy_system: bool,
) -> bool {
    if mono_override.eq_ignore_ascii_case(MONO_SENTINEL_SYSTEM) {
        true
    } else if mono_override.eq_ignore_ascii_case(MONO_SENTINEL_BUNDLED) {
        false
    } else if mono_override.is_empty() {
        preset == config::FontPreset::System
            || (preset == config::FontPreset::Default && legacy_system)
    } else {
        false
    }
}

/// Registers the bundled faces and keeps theme `font-sans` and `font-mono`
/// synchronized with user preferences. Called once from `App`.
pub fn provide_font_prefs_with(
    preset: config::FontPreset,
    ui_font: String,
    mono_font: String,
    system: bool,
    start_loader: impl FnOnce(MonoFont),
) -> MonoFont {
    let ui_font = config::sanitize_font_family(&ui_font);
    let mono_font = config::sanitize_font_family(&mono_font);
    let effective_system = effective_system_mono(preset, &mono_font, system);
    let font = MonoFont {
        preset: signal(preset),
        ui_font: signal(ui_font),
        mono_font: signal(mono_font),
        system: signal(effective_system),
        revision: signal(0),
        bundled: signal(None),
    };
    provide_context(font);
    start_loader(font);
    let langs = ui_langs();
    effect(move || {
        let lang = ui_lang(langs);
        let preset = font.preset.get();
        let ui_override = font.ui_font.get();
        let mono_override = font.mono_font.get();
        let ui_family = resolve_ui_family(preset, &ui_override, lang);
        let mono_family = resolve_mono_family(
            preset,
            font.system.get(),
            &mono_override,
            font.bundled.get(),
            lang,
        );
        set_tokens(
            build_nsh_theme_with_fonts(ui_family.as_deref(), mono_family.as_deref()).into_tokens(),
        );
    });
    font
}

/// Convenience initializer keeping older test harnesses concise.
#[cfg_attr(not(test), allow(dead_code))]
pub fn provide_mono_font(system: bool) -> MonoFont {
    let preset = if system {
        config::FontPreset::System
    } else {
        config::FontPreset::Default
    };
    provide_font_prefs_with(preset, String::new(), String::new(), system, |_| {})
}

/// Returns whether the current configuration benefits from loading the bundled JetBrains Mono NL faces.
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub fn uses_bundled_mono(preset: config::FontPreset, system: bool, mono_override: &str) -> bool {
    let cleaned = config::sanitize_font_family(mono_override);
    if !cleaned.is_empty() {
        if cleaned.eq_ignore_ascii_case(MONO_SENTINEL_BUNDLED) {
            return true;
        }
        if cleaned.eq_ignore_ascii_case(MONO_SENTINEL_SYSTEM) {
            return false;
        }
        return cleaned.to_ascii_lowercase().contains("jetbrains mono");
    }
    match preset {
        config::FontPreset::Default => !system,
        config::FontPreset::ModernSans
        | config::FontPreset::Developer
        | config::FontPreset::CjkReading => true,
        config::FontPreset::System | config::FontPreset::Classic => false,
    }
}

/// Platform-appropriate UI sans fallback list used when the UI is in Chinese.
pub fn cjk_ui_fallback() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        "PingFang SC, Microsoft YaHei UI, Noto Sans CJK SC, system-ui, sans-serif"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        "PingFang SC, Hiragino Sans GB, system-ui, sans-serif"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    {
        "Microsoft YaHei UI, Microsoft YaHei, Segoe UI, system-ui, sans-serif"
    }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "macos"),
        not(target_os = "windows")
    ))]
    {
        "Noto Sans CJK SC, WenQuanYi Micro Hei, system-ui, sans-serif"
    }
}

/// Platform-appropriate CJK monospace fallback list used when the UI is in Chinese.
pub fn cjk_mono_fallback() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        "PingFang SC, Microsoft YaHei, Noto Sans Mono CJK SC, ui-monospace, monospace"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        "PingFang SC, Hiragino Sans GB, Menlo, monospace"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    {
        "Cascadia Mono, Consolas, Microsoft YaHei UI, Microsoft YaHei, monospace"
    }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "macos"),
        not(target_os = "windows")
    ))]
    {
        "Noto Sans Mono CJK SC, Sarasa Mono SC, WenQuanYi Micro Hei Mono, DejaVu Sans Mono, monospace"
    }
}

/// System monospace stack with CJK fallback when Chinese UI uses the system mono font.
fn system_cjk_mono_stack() -> &'static str {
    #[cfg(target_arch = "wasm32")]
    {
        "ui-monospace, SFMono-Regular, Menlo, PingFang SC, Microsoft YaHei, Noto Sans Mono CJK SC, monospace"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
    {
        "Menlo, SF Mono, PingFang SC, Hiragino Sans GB, monospace"
    }
    #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
    {
        "Cascadia Mono, Consolas, Microsoft YaHei UI, Microsoft YaHei, monospace"
    }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "macos"),
        not(target_os = "windows")
    ))]
    {
        "DejaVu Sans Mono, Noto Sans Mono CJK SC, Sarasa Mono SC, WenQuanYi Micro Hei Mono, monospace"
    }
}

fn is_generic_font_keyword(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "sans-serif"
            | "serif"
            | "monospace"
            | "system-ui"
            | "ui-sans-serif"
            | "ui-serif"
            | "ui-monospace"
            | "cursive"
            | "fantasy"
    )
}

fn replace_bundled_token(stack: &str, bundled: Option<&str>) -> String {
    let replacement = bundled.filter(|s| !s.is_empty());
    let parts: Vec<String> = stack
        .split(',')
        .filter_map(|raw| {
            let item = raw.trim();
            if item.is_empty() {
                return None;
            }
            let unquoted = item.trim_matches(['"', '\'']).trim();
            if unquoted.eq_ignore_ascii_case("jetbrains mono nl") {
                Some(replacement.unwrap_or("JetBrains Mono NL").to_string())
            } else {
                Some(item.to_string())
            }
        })
        .collect();
    parts.join(", ")
}

/// The family `font-mono` should name: the bundled one unless the user
/// picked the system's or it has not registered.
#[cfg_attr(not(test), allow(dead_code))]
pub fn mono_family_for(system: bool, bundled: Option<SharedString>) -> Option<SharedString> {
    mono_family_for_lang(system, bundled, Lang::En)
}

/// Language-aware `font-mono` family. In Chinese UI, appends CJK monospace
/// fallbacks so mixed Latin + Chinese table/detail cells stay crisp and aligned.
pub fn mono_family_for_lang(
    system: bool,
    bundled: Option<SharedString>,
    lang: Lang,
) -> Option<SharedString> {
    let base = if system { None } else { bundled };
    match lang {
        Lang::En => base,
        Lang::Zh => match base {
            Some(family) => Some(SharedString::from(format!(
                "{}, {}",
                family.as_str(),
                cjk_mono_fallback()
            ))),
            None => Some(SharedString::from(system_cjk_mono_stack())),
        },
    }
}

/// Resolves the active `font-sans` value from the chosen font set and UI override.
pub fn resolve_ui_family(
    preset: config::FontPreset,
    ui_override: &str,
    lang: Lang,
) -> Option<SharedString> {
    let cleaned = config::sanitize_font_family(ui_override);
    if !cleaned.is_empty() {
        if cleaned.eq_ignore_ascii_case(UI_SENTINEL_SYSTEM) {
            return None;
        }
        if cleaned.contains(',') || is_generic_font_keyword(&cleaned) {
            return Some(SharedString::from(cleaned));
        }
        let stack = match lang {
            Lang::Zh => format!("{cleaned}, {}", cjk_ui_fallback()),
            Lang::En => {
                format!(
                    "{cleaned}, system-ui, -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif"
                )
            }
        };
        return Some(SharedString::from(stack));
    }

    let preset_stack = match preset {
        config::FontPreset::Default | config::FontPreset::System => return None,
        config::FontPreset::ModernSans => {
            "Inter, -apple-system, BlinkMacSystemFont, Segoe UI, PingFang SC, Microsoft YaHei UI, Noto Sans CJK SC, sans-serif"
        }
        config::FontPreset::Developer => {
            "Inter, SF Pro Text, Segoe UI, PingFang SC, Noto Sans CJK SC, sans-serif"
        }
        config::FontPreset::CjkReading => {
            "PingFang SC, Hiragino Sans GB, Microsoft YaHei UI, Noto Sans CJK SC, system-ui, sans-serif"
        }
        config::FontPreset::Classic => "Georgia, Songti SC, STSong, Noto Serif CJK SC, serif",
    };
    Some(SharedString::from(preset_stack))
}

fn with_mono_lang_fallback(base: &str, lang: Lang) -> String {
    match lang {
        Lang::Zh => format!("{base}, {}", cjk_mono_fallback()),
        Lang::En => format!("{base}, monospace"),
    }
}

fn resolve_mono_override(
    cleaned: &str,
    bundled: Option<SharedString>,
    lang: Lang,
) -> Option<SharedString> {
    if cleaned.eq_ignore_ascii_case(MONO_SENTINEL_BUNDLED)
        || cleaned.eq_ignore_ascii_case("jetbrains mono")
        || cleaned.eq_ignore_ascii_case("jetbrains mono nl")
    {
        return mono_family_for_lang(false, bundled, lang);
    }
    if cleaned.eq_ignore_ascii_case(MONO_SENTINEL_SYSTEM) {
        return mono_family_for_lang(true, None, lang);
    }
    if cleaned.contains(',') {
        return Some(SharedString::from(replace_bundled_token(
            cleaned,
            bundled.as_deref(),
        )));
    }
    if is_generic_font_keyword(cleaned) {
        return Some(SharedString::from(cleaned.to_string()));
    }
    Some(SharedString::from(with_mono_lang_fallback(cleaned, lang)))
}

/// Resolves the active `font-mono` value from font set, legacy flag, override, and bundled status.
pub fn resolve_mono_family(
    preset: config::FontPreset,
    system: bool,
    mono_override: &str,
    bundled: Option<SharedString>,
    lang: Lang,
) -> Option<SharedString> {
    let cleaned = config::sanitize_font_family(mono_override);
    if !cleaned.is_empty() {
        return resolve_mono_override(&cleaned, bundled, lang);
    }
    let bundled_ref = bundled.as_deref();
    match preset {
        config::FontPreset::Default => mono_family_for_lang(system, bundled, lang),
        config::FontPreset::System => mono_family_for_lang(true, None, lang),
        config::FontPreset::ModernSans => mono_family_for_lang(false, bundled, lang),
        config::FontPreset::Developer => {
            let stack = with_mono_lang_fallback(
                "Fira Code, JetBrains Mono NL, SF Mono, Cascadia Mono, Menlo, Consolas",
                lang,
            );
            Some(SharedString::from(replace_bundled_token(
                &stack,
                bundled_ref,
            )))
        }
        config::FontPreset::CjkReading => Some(SharedString::from(replace_bundled_token(
            "Sarasa Mono SC, JetBrains Mono NL, PingFang SC, Noto Sans Mono CJK SC, Menlo, Consolas, monospace",
            bundled_ref,
        ))),
        config::FontPreset::Classic => Some(SharedString::from(with_mono_lang_fallback(
            "Menlo, Monaco, Consolas, DejaVu Sans Mono",
            lang,
        ))),
    }
}

/// The app's [`MonoFont`].
pub fn mono_font() -> MonoFont {
    use_context().expect("font preferences context")
}

#[cfg(test)]
mod tests {
    use crate::prelude::*;

    #[test]
    fn family_follows_choice() {
        let jb = Some(SharedString::from("JetBrains Mono NL"));
        assert_eq!(mono_family_for(false, jb.clone()), jb);
        assert_eq!(mono_family_for(true, jb), None);
        assert_eq!(mono_family_for(false, None), None);
    }

    #[test]
    fn zh_ui_appends_cjk_mono_fallback() {
        let jb = Some(SharedString::from("JetBrains Mono NL"));
        let bundled_zh = mono_family_for_lang(false, jb.clone(), Lang::Zh).unwrap();
        assert!(
            bundled_zh.starts_with("JetBrains Mono NL, "),
            "{bundled_zh}"
        );
        assert!(bundled_zh.contains(cjk_mono_fallback()), "{bundled_zh}");

        let system_zh = mono_family_for_lang(true, jb, Lang::Zh).unwrap();
        assert!(!system_zh.contains("JetBrains Mono"), "{system_zh}");
        assert!(system_zh.contains("monospace"), "{system_zh}");
    }

    #[test]
    fn resolves_all_presets_and_custom_overrides_by_lang() {
        let jb = Some(SharedString::from("JetBrains Mono NL"));
        for preset in config::FontPreset::ALL {
            let ui_en = resolve_ui_family(preset, "", Lang::En);
            let mono_en = resolve_mono_family(preset, false, "", jb.clone(), Lang::En);
            let mono_zh = resolve_mono_family(preset, false, "", jb.clone(), Lang::Zh);
            match preset {
                config::FontPreset::Default => {
                    assert_eq!(ui_en, None);
                    assert_eq!(mono_en, jb);
                    assert!(mono_zh.unwrap().contains(cjk_mono_fallback()));
                }
                config::FontPreset::System => {
                    assert_eq!(ui_en, None);
                    assert_eq!(mono_en, None);
                    assert!(mono_zh.unwrap().contains("monospace"));
                }
                config::FontPreset::ModernSans => {
                    assert!(ui_en.unwrap().starts_with("Inter, "));
                    assert_eq!(mono_en, jb);
                }
                config::FontPreset::Developer => {
                    assert!(ui_en.unwrap().starts_with("Inter, "));
                    assert!(mono_en.unwrap().starts_with("Fira Code, JetBrains Mono NL"));
                    assert!(mono_zh.unwrap().contains(cjk_mono_fallback()));
                }
                config::FontPreset::CjkReading => {
                    assert!(ui_en.unwrap().starts_with("PingFang SC, "));
                    assert!(mono_en.unwrap().starts_with("Sarasa Mono SC, "));
                }
                config::FontPreset::Classic => {
                    assert!(ui_en.unwrap().starts_with("Georgia, "));
                    assert!(mono_en.unwrap().starts_with("Menlo, "));
                }
            }
        }

        let single_ui = resolve_ui_family(config::FontPreset::Classic, "Inter", Lang::Zh).unwrap();
        assert!(single_ui.starts_with("Inter, "), "{single_ui}");
        assert!(single_ui.contains(cjk_ui_fallback()), "{single_ui}");

        let stack_ui = resolve_ui_family(
            config::FontPreset::Default,
            "My Sans, PingFang SC, sans-serif",
            Lang::En,
        )
        .unwrap();
        assert_eq!(stack_ui.as_ref(), "My Sans, PingFang SC, sans-serif");

        assert_eq!(
            resolve_ui_family(config::FontPreset::ModernSans, UI_SENTINEL_SYSTEM, Lang::En),
            None
        );
        assert_eq!(
            resolve_mono_family(
                config::FontPreset::Classic,
                false,
                MONO_SENTINEL_BUNDLED,
                jb.clone(),
                Lang::En
            ),
            jb
        );
        assert_eq!(
            resolve_mono_family(
                config::FontPreset::Developer,
                false,
                MONO_SENTINEL_SYSTEM,
                jb,
                Lang::En
            ),
            None
        );

        assert!(uses_bundled_mono(config::FontPreset::Default, false, ""));
        assert!(!uses_bundled_mono(config::FontPreset::Default, true, ""));
        assert!(!uses_bundled_mono(config::FontPreset::System, false, ""));
        assert!(uses_bundled_mono(config::FontPreset::Developer, false, ""));
        assert!(!uses_bundled_mono(
            config::FontPreset::Developer,
            false,
            "Fira Code"
        ));
        assert!(uses_bundled_mono(
            config::FontPreset::Classic,
            false,
            MONO_SENTINEL_BUNDLED
        ));
    }
}
