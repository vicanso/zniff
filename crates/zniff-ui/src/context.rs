use nsh_core::prelude::{SharedString, Signal, locale, signal, use_context};
use zniff_core::i18n::{Lang, lang_from_tag, t};

/// Returns the active UI language override signal, falling back to OS locale.
pub fn ui_langs() -> Signal<Option<Lang>> {
    use_context::<Signal<Option<Lang>>>().unwrap_or_else(|| signal(None))
}

/// Resolves the concrete [`Lang`] for rendering from an optional override signal.
pub fn ui_lang(langs: Signal<Option<Lang>>) -> Lang {
    langs
        .get()
        .unwrap_or_else(|| lang_from_tag(locale().as_str()))
}

/// Returns a reactive bilingual translation closure for NSH text builders.
pub fn tr(zh: &'static str, en: &'static str) -> impl Fn() -> String + Copy + 'static {
    let langs = ui_langs();
    move || t(ui_lang(langs), zh, en).to_string()
}

/// Returns a reactive optional bilingual translation closure for accessibility labels.
pub fn tr_opt(
    zh: &'static str,
    en: &'static str,
) -> impl Fn() -> Option<SharedString> + Copy + 'static {
    let langs = ui_langs();
    move || Some(SharedString::from(t(ui_lang(langs), zh, en)))
}

/// Writes `text` to the system clipboard, discarding `Answer<ClipboardWrite>`.
pub fn set_clipboard(text: impl Into<String>) {
    drop(nsh_core::prelude::set_clipboard_text(text));
}
