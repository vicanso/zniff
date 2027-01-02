//! Android 7+ Network Security Config & Android 14+ Conscrypt APEX CA setup guide sheet.
//!
//! ## Motion Inventory
//! - Sheet presentation & swipe dismiss: `nsh_base::sheet` native detent spring physics.
//! - Copy & action row feedback: `MOTION_PRESS_MS` ease-out highlight without layout jump.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{set_clipboard, tr, ui_lang, ui_langs};
use zniff_ui::font::mono;
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::{
    ButtonVariant, ControlSize, RowTone, RowTrailing, TOUCH_ROW_MIN_PT, TypeRole, apply_type_role,
    ui_action_row, ui_button, ui_group_section, ui_group_text, ui_grouped_page_column,
    ui_inset_group, ui_row, ui_row_between, ui_value_slot_row,
};
use zniff_ui::theme::{accent_blue_text, fg_muted, fg_primary, status_ok_fg, status_warn_fg};

use crate::ca_manager::CaStatusKind;
use crate::state::MobileAppState;
use crate::state_onboarding::android_trusted_scope_label;
use crate::ui_helpers::{MobileSheetChrome, mobile_large_sheet, mobile_sheet_scroll_body};

/// Android 7+ `<debug-overrides>` + manifest snippet shared by `play` and `github` flavors.
pub const ANDROID_NSC_SNIPPET: &str = r#"<!-- res/xml/network_security_config.xml -->
<network-security-config>
    <debug-overrides>
        <trust-anchors>
            <certificates src="user" />
        </trust-anchors>
    </debug-overrides>
</network-security-config>

<!-- AndroidManifest.xml (<application ...>) -->
android:networkSecurityConfig="@xml/network_security_config""#;

const ANDROID_APEX_FALLBACK_SNIPPET: &str = r#"# Android 14+ (API 34+) Conscrypt APEX system CA store
# Target directory: /apex/com.android.conscrypt/cacerts/<subject_hash_old>.0
# Use a Magisk Conscrypt-TrustUserCerts module or Shizuku/root tmpfs overlay."#;

/// Reactive state slice tracking Android CA probe metadata and setup guide sheet visibility.
#[derive(Clone, Copy)]
pub struct AndroidCaGuideSignals {
    pub supported: Signal<bool>,
    pub open: Signal<bool>,
    pub probing: Signal<bool>,
    pub trust_scope: Signal<Option<String>>,
    pub allow_root_ca_helper: Signal<bool>,
    pub helper_info: Signal<String>,
}

impl AndroidCaGuideSignals {
    pub fn new(supported: bool) -> Self {
        Self {
            supported: signal(supported),
            open: signal(false),
            probing: signal(false),
            trust_scope: signal(None),
            allow_root_ca_helper: signal(false),
            helper_info: signal(String::new()),
        }
    }
}

/// Renders the Android CA Setup Guide bottom sheet attached to `mobile_root_shell`.
pub fn android_ca_guide_sheet_overlay(state: MobileAppState) -> impl IntoElement {
    let open = state.ca_guide.open;
    let close_st = state.clone();
    let body_st = state.clone();
    mobile_large_sheet(
        state,
        open,
        MobileSheetChrome {
            title: ("Android 证书配置指南", "Android CA Setup Guide"),
            sheet_a11y: ("Android 证书配置指南", "Android CA Setup Guide"),
            grabber_a11y: ("调整证书配置指南面板", "Resize Android CA guide sheet"),
            cancel_test_id: "android-ca-guide-cancel",
        },
        move || close_st.close_android_ca_guide_sheet(),
        move || guide_scroll_body(body_st.clone()).into_element(),
    )
}

fn guide_scroll_body(state: MobileAppState) -> impl IntoElement {
    let langs = ui_langs();
    let allow_root = state.ca_guide.allow_root_ca_helper;
    let helper_sig = state.ca_guide.helper_info;
    let st_apex = state.clone();

    let nsc_card = copyable_snippet_card(
        state.clone(),
        langs,
        SnippetCardSpec {
            section_title: ("Android 7+ 调试信任配置", "Android 7+ Debug Trust Config"),
            card_label: ("network_security_config.xml", "network_security_config.xml"),
            footer: (
                "Android 7.0+ 应用默认不信任用户根证书；在调试包中配置上述文件即可解密 HTTPS。",
                "Apps on Android 7+ ignore user CAs by default; add this config for debug builds.",
            ),
            copy_test_id: "android-ca-copy-nsc",
            copy_a11y: (
                "复制 Network Security Config 配置",
                "Copy Network Security Config snippet",
            ),
            copied_toast: (
                "已复制 Network Security Config 片段",
                "Copied Network Security Config snippet",
            ),
        },
        Rc::new(|| ANDROID_NSC_SNIPPET.to_string()),
    );

    let apex_card = when(
        move || allow_root.get(),
        move || {
            let h_sig = helper_sig;
            copyable_snippet_card(
                st_apex.clone(),
                langs,
                SnippetCardSpec {
                    section_title: (
                        "Android 14+ 系统证书助手（Root / Magisk / Shizuku）",
                        "Android 14+ System CA Helper (Root / Magisk / Shizuku)",
                    ),
                    card_label: ("/apex/com.android.conscrypt/cacerts", "/apex/com.android.conscrypt/cacerts"),
                    footer: (
                        "仅限 GitHub 版本及已 Root 测试机；Android 14+ 系统证书由 Conscrypt APEX 挂载。",
                        "GitHub edition only for rooted/Magisk/Shizuku devices; Android 14+ uses Conscrypt APEX.",
                    ),
                    copy_test_id: "android-ca-copy-apex",
                    copy_a11y: ("复制系统证书安装命令", "Copy System CA helper snippet"),
                    copied_toast: ("已复制系统证书安装命令", "Copied System CA helper snippet"),
                },
                Rc::new(move || {
                    let info = h_sig.get();
                    if info.trim().is_empty() {
                        ANDROID_APEX_FALLBACK_SNIPPET.to_string()
                    } else {
                        info
                    }
                }),
            )
            .into_element()
        },
    );

    mobile_sheet_scroll_body(
        ui_grouped_page_column()
            .px_4()
            .pb_6()
            .child(guide_status_section(state, langs))
            .child(nsc_card)
            .child(apex_card),
    )
}

fn guide_status_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let ca_sig = state.ca_state;
    let scope_sig = state.ca_guide.trust_scope;
    let probing_sig = state.ca_guide.probing;
    let install_st = state.clone();
    let probe_st = state;

    let status_row = ui_value_slot_row(
        tr("当前证书状态", "CA Trust Status"),
        ui_row()
            .gap_1p5()
            .items_center()
            .child(view().w(px(8.0)).h(px(8.0)).rounded_full().bg(move || {
                match ca_sig.with(|c| c.trust_status) {
                    CaStatusKind::Trusted => status_ok_fg(),
                    CaStatusKind::InstalledUntrusted => status_warn_fg(),
                    CaStatusKind::NotInstalled => fg_muted(),
                }
            }))
            .child(
                apply_type_role(
                    text(move || {
                        let lang = ui_lang(langs);
                        let scope = scope_sig.get();
                        ca_sig.with(|ca| match ca.trust_status {
                            CaStatusKind::Trusted => {
                                let label = scope
                                    .as_deref()
                                    .map(|s| android_trusted_scope_label(s, lang))
                                    .unwrap_or_else(|| t(lang, "已信任", "Trusted"));
                                SharedString::from(label)
                            }
                            CaStatusKind::InstalledUntrusted => {
                                SharedString::from(t(lang, "已安装待信任", "Needs Trust"))
                            }
                            CaStatusKind::NotInstalled => {
                                SharedString::from(t(lang, "未安装", "Not Installed"))
                            }
                        })
                    }),
                    TypeRole::Body,
                )
                .text_color(move || match ca_sig.with(|c| c.trust_status) {
                    CaStatusKind::Trusted => status_ok_fg(),
                    CaStatusKind::InstalledUntrusted => status_warn_fg(),
                    CaStatusKind::NotInstalled => fg_muted(),
                }),
            ),
    );

    let install_row = ui_action_row(
        tr("安装根证书", "Install CA Certificate"),
        RowTone::Accent,
        None,
        RowTrailing::None,
    )
    .test_id("android-ca-guide-install")
    .on_press(move || install_st.install_ca_profile());

    let busy_cb: Rc<dyn Fn() -> bool> = Rc::new(move || probing_sig.get());
    let recheck_row = ui_action_row(
        tr("重新检测 AndroidCAStore", "Re-check AndroidCAStore"),
        RowTone::Accent,
        None,
        RowTrailing::Busy(busy_cb),
    )
    .test_id("android-ca-recheck")
    .on_press(move || probe_st.probe_android_ca_store(true));

    ui_group_section(
        ui_group_text(tr("Android 根证书检测", "Android CA Store Probe")),
        None,
        ui_inset_group(vec![
            status_row.into_element(),
            install_row.into_element(),
            recheck_row.into_element(),
        ]),
    )
}

struct SnippetCardSpec {
    section_title: (&'static str, &'static str),
    card_label: (&'static str, &'static str),
    footer: (&'static str, &'static str),
    copy_test_id: &'static str,
    copy_a11y: (&'static str, &'static str),
    copied_toast: (&'static str, &'static str),
}

fn copyable_snippet_card(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
    spec: SnippetCardSpec,
    snippet_fn: Rc<dyn Fn() -> String>,
) -> impl IntoElement {
    let done = signal(false);
    let timer = Rc::new(RefCell::new(None::<Spawned<()>>));
    let timer_cleanup = Rc::clone(&timer);
    cleanup(move || {
        if let Some(prev) = timer_cleanup.borrow_mut().take() {
            prev.cancel();
        }
    });

    let copy_src = Rc::clone(&snippet_fn);
    let text_src = snippet_fn;
    let toast_msg = spec.copied_toast;
    let copy_a11y = spec.copy_a11y;
    let copy_btn = ui_button(ButtonVariant::Secondary, ControlSize::Xs)
        .test_id(spec.copy_test_id)
        .accessibility_label(move || {
            let txt = if done.get() {
                t(ui_lang(langs), "✓ 已复制", "✓ Copied")
            } else {
                t(ui_lang(langs), copy_a11y.0, copy_a11y.1)
            };
            Some(SharedString::from(txt))
        })
        .on_press(move || {
            set_clipboard((copy_src)());
            let _ = done.try_set(true);
            if let Some(prev) =
                timer
                    .borrow_mut()
                    .replace(set_timeout(Duration::from_millis(1800), move || {
                        let _ = done.try_set(false);
                    }))
            {
                prev.cancel();
            }
            state.notify(toast_msg.0, toast_msg.1, false);
        })
        .child(glyph_px(
            13.0,
            move || {
                if done.get() {
                    Glyph::Check
                } else {
                    Glyph::Copy
                }
            },
            move || {
                color(if done.get() {
                    status_ok_fg()
                } else {
                    accent_blue_text()
                })
            },
        ))
        .child(
            apply_type_role(
                text(move || {
                    SharedString::from(if done.get() {
                        t(ui_lang(langs), "✓ 已复制", "✓ Copied")
                    } else {
                        t(ui_lang(langs), "复制", "Copy")
                    })
                }),
                TypeRole::Label,
            )
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                if done.get() {
                    status_ok_fg()
                } else {
                    fg_primary()
                }
            }),
        );

    let header_row = ui_row_between()
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2()
        .gap_2()
        .items_center()
        .child(
            apply_type_role(
                text(tr(spec.card_label.0, spec.card_label.1)),
                TypeRole::Caption,
            )
            .flex_1()
            .min_w(px(0.0))
            .text_color(fg_muted()),
        )
        .child(copy_btn);

    let code_row = view().w_full().px_4().py_3().child(
        apply_type_role(
            mono(move || SharedString::from((text_src)())),
            TypeRole::Mono,
        )
        .line_height(move || scaled_px(17.0))
        .text_color(fg_primary()),
    );

    ui_group_section(
        ui_group_text(tr(spec.section_title.0, spec.section_title.1)),
        Some(tr(spec.footer.0, spec.footer.1).into_reactive()),
        ui_inset_group(vec![header_row.into_element(), code_row.into_element()]),
    )
}
