//! Mobile Pro Settings UI (`play` Google Play Billing vs `github` offline Ed25519 keys).

use std::rc::Rc;

use nsh_base::{LinkOpenWith, link};
use nsh_core::prelude::*;
use zniff_core::i18n::{Lang, t};
use zniff_core::license::{LicensePlan, LicenseSummary, LicenseTier, format_unix_date_utc};
use zniff_ui::appearance::scaled_px;
use zniff_ui::context::{set_clipboard, tr, ui_lang};
use zniff_ui::icon::{Glyph, glyph_px};
use zniff_ui::kit::*;
use zniff_ui::theme::*;

use crate::header_actions::confirm_destructive;
use crate::state::MobileAppState;
pub use crate::state_pro::{PLAY_PRODUCT_LIFETIME, PLAY_PRODUCT_YEARLY};

const GITHUB_PRICING_URL: &str = "https://zniff.dev/pricing";

/// Settings group enforcing strict Play Billing vs GitHub offline Ed25519 isolation.
pub(crate) fn settings_pro_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    let channel_sig = state.pro.distribution_channel;
    dynamic(move || {
        let ch = channel_sig.get();
        let st = state.clone();
        untracked(move || {
            if ch == "play" {
                play_billing_section(st, langs).into_element()
            } else {
                offline_license_section(st, langs, ch == "github").into_element()
            }
        })
    })
}

fn pro_status_row(
    summary_sig: Signal<LicenseSummary>,
    langs: Signal<Option<Lang>>,
) -> impl IntoElement {
    ui_value_slot_row(
        tr("当前授权", "License Status"),
        dynamic(move || {
            let summary = summary_sig.get();
            let lang = ui_lang(langs);
            let (label, tone) = match summary.tier {
                LicenseTier::ProLicensed => (
                    t(lang, "Pro 已激活", "Pro Active").to_string(),
                    BadgeTone::Ok,
                ),
                LicenseTier::ProTrial => {
                    let days = summary.trial_days_left.max(1);
                    let txt = match lang {
                        Lang::Zh => format!("14 天试用 · 剩余 {days} 天"),
                        Lang::En => format!("Pro Trial · {days}d left"),
                    };
                    (txt, BadgeTone::Accent)
                }
                LicenseTier::Free => (
                    t(lang, "基础免费版", "Free Edition").to_string(),
                    BadgeTone::Neutral,
                ),
            };
            ui_badge(label, tone)
                .test_id("mobile-pro-status-badge")
                .into_element()
        }),
    )
    .test_id("mobile-pro-status-row")
}

fn play_billing_section(state: MobileAppState, langs: Signal<Option<Lang>>) -> impl IntoElement {
    let play_sig = state.pro.play_billing;
    let summary_sig = state.pro.license_summary;
    let busy_sig = state.pro.billing_busy;
    let is_busy: Rc<dyn Fn() -> bool> = Rc::new(move || busy_sig.get());
    let (buy_y_st, buy_l_st, res_st) = (state.clone(), state.clone(), state);

    let body = dynamic(move || {
        let play = play_sig.get();
        let mut rows: Vec<AnyElement> = vec![pro_status_row(summary_sig, langs).into_element()];
        if play.active {
            let sku_label = match play.product_id.as_str() {
                PLAY_PRODUCT_LIFETIME => tr(
                    "Pro 买断版（zniff_pro_lifetime）",
                    "Pro Lifetime (zniff_pro_lifetime)",
                ),
                _ => tr(
                    "Pro 年度订阅（zniff_pro_yearly）",
                    "Pro Yearly (zniff_pro_yearly)",
                ),
            };
            rows.push(ui_value_row(tr("已购项目", "Active Plan"), sku_label).into_element());
        } else {
            let st_y = buy_y_st.clone();
            let st_l = buy_l_st.clone();
            rows.push(
                play_product_row(
                    "mobile-play-buy-yearly",
                    tr("年度订阅 Pro", "Pro Yearly"),
                    play.formatted_price_yearly,
                    busy_sig,
                    move || st_y.trigger_play_purchase(PLAY_PRODUCT_YEARLY),
                )
                .into_element(),
            );
            rows.push(
                play_product_row(
                    "mobile-play-buy-lifetime",
                    tr("永久买断 Pro", "Pro Lifetime"),
                    play.formatted_price_lifetime,
                    busy_sig,
                    move || st_l.trigger_play_purchase(PLAY_PRODUCT_LIFETIME),
                )
                .into_element(),
            );
        }
        let restore_act = res_st.clone();
        rows.push(
            ui_action_row(
                tr("恢复购买", "Restore Purchases"),
                RowTone::Accent,
                Some(Glyph::Refresh),
                RowTrailing::Busy(Rc::clone(&is_busy)),
            )
            .test_id("mobile-play-restore")
            .disabled(move || busy_sig.get())
            .on_press(move || restore_act.trigger_play_restore())
            .into_element(),
        );
        ui_inset_group(rows).into_element()
    });

    ui_group_section(
        ui_group_text(tr("zniff Pro（Google Play）", "zniff Pro (Google Play)")),
        ui_group_text(tr(
            "核心抓包、过滤与 HAR 永久免费。年度订阅可随时在 Google Play 订阅设置取消；使用即表示同意应用商店详情页公布的隐私政策与服务条款。",
            "Core capture, filtering & HAR remain free forever. Yearly subscriptions auto-renew until cancelled in Google Play Subscriptions. Privacy Policy and Terms of Service are linked on the Store listing.",
        )),
        body,
    )
}

fn play_product_row(
    test_id: &'static str,
    label: impl IntoReactive<SharedString>,
    price: String,
    busy_sig: Signal<bool>,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    let trailing = if price.trim().is_empty() {
        RowTrailing::Chevron
    } else {
        RowTrailing::Value(SharedString::from(price).into_reactive())
    };
    ui_action_row(label, RowTone::Accent, Some(Glyph::Star), trailing)
        .test_id(test_id)
        .disabled(move || busy_sig.get())
        .on_press(on_press)
}

fn offline_license_section(
    state: MobileAppState,
    langs: Signal<Option<Lang>>,
    show_buy_link: bool,
) -> impl IntoElement {
    let summary_sig = state.pro.license_summary;
    let draft_sig = state.pro.license_draft;
    let err_sig = state.pro.license_error;
    let (act_st, sub_st, deact_st) = (state.clone(), state.clone(), state);

    let body = dynamic(move || {
        let summary = summary_sig.get();
        let lang = ui_lang(langs);
        let mut rows: Vec<AnyElement> = vec![pro_status_row(summary_sig, langs).into_element()];

        if summary.tier == LicenseTier::ProLicensed
            && let Some(claims) = summary.claims.as_ref()
        {
            let plan = match claims.plan {
                LicensePlan::ProLifetime => t(lang, "Pro 买断版", "Pro Lifetime"),
                LicensePlan::ProSubscription => t(lang, "Pro 订阅版", "Pro Subscription"),
            };
            let updates = claims
                .updates_until
                .map(format_unix_date_utc)
                .unwrap_or_else(|| t(lang, "永久更新", "Lifetime").to_string());
            rows.push(
                ui_value_row(tr("授权邮箱", "Licensed To"), claims.email.clone()).into_element(),
            );
            rows.push(
                ui_value_row_mono(tr("许可证编号", "License ID"), claims.license_id.clone())
                    .into_element(),
            );
            rows.push(ui_value_row(tr("授权方案", "Plan"), plan).into_element());
            rows.push(ui_value_row_mono(tr("更新维护期", "Updates Until"), updates).into_element());

            let d_st = deact_st.clone();
            rows.push(
                ui_action_row(
                    tr("移除此设备许可证", "Deactivate"),
                    RowTone::Destructive,
                    None,
                    RowTrailing::None,
                )
                .test_id("mobile-pro-deactivate")
                .on_press(move || {
                    let confirm_st = d_st.clone();
                    confirm_destructive(
                        &d_st,
                        t(lang, "移除此设备许可证？", "Deactivate this device?"),
                        t(
                            lang,
                            "移除后试用期若已结束将回到免费版，可随时重新粘贴 ZNIFF1 密钥激活。",
                            "Pro features revert to Free if the trial expired. You can re-activate anytime.",
                        ),
                        t(lang, "移除", "Deactivate"),
                        move || confirm_st.deactivate_offline_license(),
                    );
                })
                .into_element(),
            );
        }

        rows.push(
            offline_key_entry_cell(draft_sig, err_sig, act_st.clone(), sub_st.clone())
                .into_element(),
        );
        if show_buy_link {
            rows.push(github_buy_link_row().into_element());
        }
        ui_inset_group(rows).into_element()
    });

    ui_group_section(
        ui_group_text(tr("zniff Pro 授权", "zniff Pro License")),
        ui_group_text(tr(
            "采用 Ed25519 纯离线验签；规则引擎、目标应用分流与桌面桥接为 Pro 能力，核心抓包、过滤、详情、CA、单条重放与 HAR 导出永久免费。",
            "Verified offline via Ed25519. Rules, Target Apps & Desktop Bridge unlock with Pro; core capture, filtering, inspection, CA, replay & HAR are free forever.",
        )),
        body,
    )
}

fn offline_key_entry_cell(
    draft_sig: Signal<String>,
    err_sig: Signal<Option<String>>,
    act_st: MobileAppState,
    sub_st: MobileAppState,
) -> impl IntoElement {
    let input = ui_cell_text_input(
        move || draft_sig.get(),
        tr("离线许可证密钥", "Offline License Key"),
        "ZNIFF1.eyJ...",
        move |next| {
            draft_sig.set(next.to_string());
            if err_sig.with_untracked(Option::is_some) {
                err_sig.set(None);
            }
        },
    )
    .test_id("mobile-license-key-input")
    .auto_correct(false)
    .auto_capitalize(AutoCapitalize::None)
    .on_submit(move |_: &str| sub_st.activate_offline_license());

    ui_col()
        .w_full()
        .px_4()
        .py_2p5()
        .gap_2()
        .child(
            ui_row()
                .w_full()
                .items_center()
                .gap_2()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(input),
                )
                .child(
                    ui_button(ButtonVariant::Primary, ControlSize::Sm)
                        .test_id("mobile-license-activate")
                        .disabled(move || draft_sig.with(|s| s.trim().is_empty()))
                        .on_press(move || act_st.activate_offline_license())
                        .child(
                            apply_type_role(text(tr("激活", "Activate")), TypeRole::Label)
                                .text_color(fg_on_accent()),
                        ),
                ),
        )
        .child(when(
            move || err_sig.with(Option::is_some),
            move || {
                apply_type_role(
                    text(move || SharedString::from(err_sig.get().unwrap_or_default())),
                    TypeRole::Caption,
                )
                .test_id("mobile-license-error")
                .text_color(status_err_fg())
            },
        ))
}

fn github_buy_link_row() -> impl IntoElement {
    link()
        .href(GITHUB_PRICING_URL)
        .open_with(LinkOpenWith::App)
        .test_id("mobile-pro-buy-link")
        .on_open(move |_: &SharedString| {
            spawn(async move {
                if !open_url(GITHUB_PRICING_URL).await {
                    set_clipboard(GITHUB_PRICING_URL);
                }
            });
        })
        .w_full()
        .min_h(move || scaled_px(TOUCH_ROW_MIN_PT))
        .px_4()
        .py_2p5()
        .gap_2()
        .flex_row()
        .items_center()
        .justify_between()
        .active(|s| s.bg(bg_cell_pressed()))
        .child(
            ui_row()
                .items_center()
                .gap_2()
                .child(glyph_px(
                    14.0,
                    || Glyph::Globe,
                    || color(accent_blue_text()),
                ))
                .child(
                    apply_type_role(
                        text(tr("购买 Pro 许可证", "Buy Pro License")),
                        TypeRole::Body,
                    )
                    .text_color(accent_blue_text()),
                ),
        )
        .child(glyph_px(14.0, || Glyph::ChevronRight, || color(fg_muted())))
}
