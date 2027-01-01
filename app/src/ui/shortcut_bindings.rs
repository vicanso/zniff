//! User-customizable workspace keyboard shortcut model, conflict checks, and keymap conversion.

#[allow(unused_imports)]
use super::*;

use std::collections::BTreeMap;

use nsh_core::keymap::{Key, Keystroke, Modifiers, When};
use nsh_core::platform::Os;

/// Rebindable workspace shortcut actions stored under `[shortcuts]` in `config.toml`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShortcutAction {
    FocusFilter,
    ClearSession,
    ReplayFlow,
    InsertMarker,
    SaveSession,
    OpenSession,
    CommandPalette,
    OpenSettings,
    OpenShortcuts,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

impl ShortcutAction {
    pub(crate) const ALL: [Self; 12] = [
        Self::FocusFilter,
        Self::ClearSession,
        Self::ReplayFlow,
        Self::InsertMarker,
        Self::SaveSession,
        Self::OpenSession,
        Self::CommandPalette,
        Self::OpenSettings,
        Self::OpenShortcuts,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
    ];

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::FocusFilter => "focus_filter",
            Self::ClearSession => "clear_session",
            Self::ReplayFlow => "replay_flow",
            Self::InsertMarker => "insert_marker",
            Self::SaveSession => "save_session",
            Self::OpenSession => "open_session",
            Self::CommandPalette => "command_palette",
            Self::OpenSettings => "open_settings",
            Self::OpenShortcuts => "open_shortcuts",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ZoomReset => "zoom_reset",
        }
    }

    pub(crate) const fn default_spec(self) -> &'static str {
        match self {
            Self::FocusFilter => "mod+f",
            Self::ClearSession => "mod+k",
            Self::ReplayFlow => "mod+r",
            Self::InsertMarker => "mod+shift+m",
            Self::SaveSession => "mod+s",
            Self::OpenSession => "mod+o",
            Self::CommandPalette => "mod+shift+p",
            Self::OpenSettings => "mod+,",
            Self::OpenShortcuts => "mod+/",
            Self::ZoomIn => "mod+=",
            Self::ZoomOut => "mod+-",
            Self::ZoomReset => "mod+0",
        }
    }

    pub(crate) const fn when_mode(self) -> When {
        match self {
            Self::FocusFilter | Self::ClearSession | Self::ReplayFlow | Self::InsertMarker => {
                When::Auto
            }
            Self::SaveSession
            | Self::OpenSession
            | Self::CommandPalette
            | Self::OpenSettings
            | Self::OpenShortcuts
            | Self::ZoomIn
            | Self::ZoomOut
            | Self::ZoomReset => When::Always,
        }
    }

    pub(crate) const fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::FocusFilter => ("聚焦列表过滤输入框", "Focus list filter input"),
            Self::ClearSession => ("清空会话流量", "Clear session flows"),
            Self::ReplayFlow => ("重放当前选中的流量", "Replay selected flow"),
            Self::InsertMarker => ("插入会话时间标记", "Insert session marker"),
            Self::SaveSession => ("保存当前会话", "Save current session"),
            Self::OpenSession => ("打开会话文件", "Open session file"),
            Self::CommandPalette => ("打开 / 关闭命令面板", "Toggle Command Palette"),
            Self::OpenSettings => ("打开 / 关闭设置", "Toggle Settings"),
            Self::OpenShortcuts => ("打开 / 关闭快捷键速查", "Toggle Keyboard Shortcuts"),
            Self::ZoomIn => ("放大界面与字体", "Zoom in UI & fonts"),
            Self::ZoomOut => ("缩小界面与字体", "Zoom out UI & fonts"),
            Self::ZoomReset => ("重置界面与字体缩放", "Reset UI & font zoom"),
        }
    }
}

/// Non-destructive validation feedback displayed while recording in [`shortcuts_modal`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutNotice {
    NeedsModifier {
        badge: String,
    },
    Reserved {
        badge: String,
    },
    InvalidSpec,
    Conflict {
        badge: String,
        other: ShortcutAction,
    },
}

impl ShortcutNotice {
    pub(crate) fn text(&self, lang: Lang) -> String {
        match self {
            Self::NeedsModifier { badge } => match lang {
                Lang::Zh => {
                    format!("「{badge}」需搭配修饰键（如 ⌘ / Ctrl / Alt）或使用功能键 F1–F24")
                }
                Lang::En => format!(
                    "\"{badge}\" needs a modifier key (Cmd / Ctrl / Alt) or a function key F1–F24"
                ),
            },
            Self::Reserved { badge } => match lang {
                Lang::Zh => format!("「{badge}」为系统或编辑保留快捷键，不可绑定"),
                Lang::En => format!("\"{badge}\" is reserved by the system or text editing"),
            },
            Self::InvalidSpec => {
                t(lang, "无法识别该按键组合", "Unrecognized key combination").to_string()
            }
            Self::Conflict { badge, other } => {
                let (zh, en) = other.label();
                match lang {
                    Lang::Zh => format!("「{badge}」已被「{zh}」占用，未覆盖原绑定"),
                    Lang::En => format!("\"{badge}\" is already assigned to \"{en}\""),
                }
            }
        }
    }
}

/// Reactive store of user shortcut overrides + validation notice shared via [`ProfileSignals`].
#[derive(Clone, Copy)]
pub(crate) struct ShortcutBindings {
    pub(crate) overrides: Signal<BTreeMap<String, String>>,
    pub(crate) notice: Signal<Option<ShortcutNotice>>,
}

impl ShortcutBindings {
    pub(crate) fn new(saved: &BTreeMap<String, String>) -> Self {
        Self {
            overrides: signal(config::sanitize_shortcuts(saved.clone())),
            notice: signal(None),
        }
    }

    pub(crate) fn default_only() -> Self {
        Self {
            overrides: signal(BTreeMap::new()),
            notice: signal(None),
        }
    }

    /// Returns `Some(override)` when customized (`""` = explicitly unbound), or `None` for default.
    pub(crate) fn override_for(self, action: ShortcutAction) -> Option<String> {
        self.overrides.with(|map| map.get(action.id()).cloned())
    }

    /// Returns effective keystroke spec (`None` when unbound by user).
    pub(crate) fn effective_spec(self, action: ShortcutAction) -> Option<String> {
        match self.override_for(action) {
            None => Some(action.default_spec().to_string()),
            Some(s) if s.is_empty() => None,
            Some(s) => Some(s),
        }
    }

    pub(crate) fn is_overridden(self, action: ShortcutAction) -> bool {
        self.overrides.with(|map| map.contains_key(action.id()))
    }

    pub(crate) fn has_any_overrides(self) -> bool {
        self.overrides.with(|map| !map.is_empty())
    }

    pub(crate) fn effective_badge(self, action: ShortcutAction, apple: bool) -> String {
        match self.effective_spec(action) {
            Some(spec) => format_shortcut_badge(&spec, apple),
            None => String::new(),
        }
    }

    /// Converts an NSH `ShortcutInput` string (`"cmd+k"`, `"ctrl+shift+f"`) to portable
    /// `"mod+..."` notation when possible and applies validated transition + persistence.
    pub(crate) fn record_shortcut(
        self,
        controls: Option<&Arc<Controls>>,
        action: ShortcutAction,
        recorded: &str,
        apple: bool,
    ) {
        let trimmed = recorded.trim();
        if trimmed.is_empty() {
            self.notice.set(None);
            self.commit_map(controls, |map| {
                map.insert(action.id().to_string(), String::new());
            });
            return;
        }
        let Ok(stroke) = Keystroke::parse_with(trimmed, apple) else {
            self.notice.set(Some(ShortcutNotice::InvalidSpec));
            return;
        };
        if !has_allowed_shortcut_modifiers(stroke) {
            self.notice.set(Some(ShortcutNotice::NeedsModifier {
                badge: format_keystroke_badge(stroke, apple),
            }));
            return;
        }
        let portable = portable_spec_from_keystroke(stroke, apple);
        if is_disallowed_shortcut(&portable, stroke, apple) {
            self.notice.set(Some(ShortcutNotice::Reserved {
                badge: format_keystroke_badge(stroke, apple),
            }));
            return;
        }
        if let Some(conflict) = self.find_conflict(action, stroke, apple) {
            self.notice.set(Some(ShortcutNotice::Conflict {
                badge: format_keystroke_badge(stroke, apple),
                other: conflict,
            }));
            return;
        }
        self.notice.set(None);
        let default_eq = Keystroke::parse_with(action.default_spec(), apple)
            .ok()
            .is_some_and(|def| def == stroke);
        self.commit_map(controls, |map| {
            if default_eq {
                map.remove(action.id());
            } else {
                map.insert(action.id().to_string(), portable);
            }
        });
    }

    pub(crate) fn reset_shortcut(self, controls: Option<&Arc<Controls>>, action: ShortcutAction) {
        self.notice.set(None);
        self.commit_map(controls, |map| {
            map.remove(action.id());
        });
    }

    pub(crate) fn reset_all(self, controls: Option<&Arc<Controls>>) {
        self.notice.set(None);
        self.commit_map(controls, |map| map.clear());
    }

    fn find_conflict(
        self,
        target: ShortcutAction,
        candidate: Keystroke,
        apple: bool,
    ) -> Option<ShortcutAction> {
        ShortcutAction::ALL.into_iter().find(|&other| {
            if other == target {
                return false;
            }
            self.effective_spec(other)
                .and_then(|spec| Keystroke::parse_with(&spec, apple).ok())
                .is_some_and(|existing| existing == candidate)
        })
    }

    fn commit_map(
        self,
        controls: Option<&Arc<Controls>>,
        mutate: impl FnOnce(&mut BTreeMap<String, String>),
    ) {
        let mut next = self.overrides.get_untracked();
        mutate(&mut next);
        let clean = config::sanitize_shortcuts(next);
        self.overrides.set(clean.clone());
        if let Some(ctrl) = controls {
            ui_save_pref(ctrl, PrefName::Shortcuts, move |cfg| cfg.shortcuts = clean);
        }
    }
}

fn format_keystroke_badge(stroke: Keystroke, apple: bool) -> String {
    let os = if apple { Os::MacOs } else { Os::Linux };
    stroke.label(os, apple)
}

/// Binds a customizable shortcut action dynamically using either a user override or its default.
pub(crate) fn bind_rebindable_action(
    shortcuts: ShortcutBindings,
    action: ShortcutAction,
    run: impl Fn() + 'static,
) {
    let opts = KeyOptions {
        when: action.when_mode(),
        ..KeyOptions::default()
    };
    match shortcuts.override_for(action) {
        Some(custom) if custom.is_empty() => {}
        Some(custom) => on_key_with(&custom, opts, move |_| run()),
        None => on_key_with(action.default_spec(), opts, move |_| run()),
    }
}

/// Invokes `bind_default` when uncustomized so literal `on_key` audits stay in `app_shell`,
/// otherwise delegates to [`bind_rebindable_action`].
pub(crate) fn bind_slot(
    shortcuts: ShortcutBindings,
    action: ShortcutAction,
    bind_default: impl FnOnce(),
    run: impl Fn() + 'static,
) {
    if shortcuts.override_for(action).is_none() {
        bind_default();
    } else {
        bind_rebindable_action(shortcuts, action, run);
    }
}

fn has_allowed_shortcut_modifiers(stroke: Keystroke) -> bool {
    let m = stroke.modifiers;
    if m.cmd || m.ctrl || m.alt {
        return true;
    }
    matches!(stroke.key, Key::F(_))
}

fn portable_spec_from_keystroke(stroke: Keystroke, apple: bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let m = stroke.modifiers;
    let is_mod = if apple {
        m.cmd && !m.ctrl
    } else {
        m.ctrl && !m.cmd
    };
    if is_mod {
        parts.push("mod");
    } else {
        if m.ctrl {
            parts.push("ctrl");
        }
        if m.cmd {
            parts.push("cmd");
        }
    }
    if m.alt {
        parts.push("alt");
    }
    if m.shift {
        parts.push("shift");
    }
    let normalized = Keystroke {
        modifiers: Modifiers::default(),
        key: stroke.key,
    }
    .to_string();
    if parts.is_empty() {
        normalized
    } else {
        format!("{}+{normalized}", parts.join("+"))
    }
}

fn is_disallowed_shortcut(portable: &str, stroke: Keystroke, apple: bool) -> bool {
    if !config::is_valid_shortcut_override(portable) {
        return true;
    }
    if stroke.modifiers == Modifiers::default()
        && matches!(
            stroke.key,
            Key::Escape
                | Key::Enter
                | Key::Tab
                | Key::Up
                | Key::Down
                | Key::Backspace
                | Key::Delete
        )
    {
        return true;
    }
    if portable == "mod+enter" || portable == "mod+shift+=" {
        return true;
    }
    let check_os = if apple { Os::MacOs } else { Os::Linux };
    stroke.reserved(check_os).is_some() || stroke.reserved(Os::Windows).is_some()
}
