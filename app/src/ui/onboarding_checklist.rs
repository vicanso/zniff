//! Live 4-step onboarding setup checklist rendered at the top of the empty-state card.

#[allow(unused_imports)]
use super::*;

/// Session-level flow milestones used to auto-check onboarding steps 3 and 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct OnboardingTraffic {
    /// Total flows recorded in the current session.
    pub(crate) total_flows: usize,
    /// True once at least one decrypted HTTPS or HTTP/2 flow without error is recorded.
    pub(crate) has_decrypted_https: bool,
    /// True when at least one flow failed with a TLS / certificate / tunnel error.
    pub(crate) has_tls_error: bool,
}

impl OnboardingTraffic {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn from_flows<'a>(flows: impl IntoIterator<Item = &'a session::Flow>) -> Self {
        let mut out = Self::default();
        for flow in flows {
            if flow.is_marker() {
                continue;
            }
            out.total_flows += 1;
            if is_decrypted_https_flow(flow) {
                out.has_decrypted_https = true;
            } else if is_tls_failure_flow(flow) {
                out.has_tls_error = true;
            }
        }
        out
    }

    pub(crate) fn from_session(session: &session::Session) -> Self {
        let mut out = Self {
            total_flows: session.non_marker_len(),
            has_decrypted_https: false,
            has_tls_error: false,
        };
        for flow in session.iter().rev() {
            if flow.is_marker() {
                continue;
            }
            if is_decrypted_https_flow(flow) {
                out.has_decrypted_https = true;
            } else if is_tls_failure_flow(flow) {
                out.has_tls_error = true;
            }
            if out.has_decrypted_https && out.has_tls_error {
                break;
            }
        }
        out
    }
}

fn is_decrypted_https_flow(flow: &session::Flow) -> bool {
    if flow.is_marker() || flow.error.is_some() || flow.protocol == session::Protocol::Tunnel {
        return false;
    }
    flow.protocol == session::Protocol::Http2
        || flow.url.starts_with("https://")
        || flow.url.starts_with("wss://")
}

fn is_tls_failure_flow(flow: &session::Flow) -> bool {
    if !flow.is_failed() {
        return false;
    }
    let Some(err) = flow.error.as_deref() else {
        return false;
    };
    if is_non_actionable_notice(&err.to_ascii_lowercase()) {
        return false;
    }
    match classify_error(flow.status, err) {
        Some(ErrorCategory::TlsTrust) => true,
        Some(ErrorCategory::NetworkUpstream | ErrorCategory::ProxyAuth) => false,
        None => flow.protocol == session::Protocol::Tunnel && !flow.is_non_http_tunnel(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChecklistStepId {
    ProxyListening,
    RootCaTrusted,
    FirstHttp,
    FirstHttps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepStatus {
    Done,
    Info,
    ActionRequired,
    Waiting,
}

/// Number of checklist steps whose readiness can be objectively verified on the host.
pub(crate) const VERIFIABLE_CHECKLIST_TOTAL: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChecklistInput {
    pub(crate) running: bool,
    pub(crate) listen_addr: String,
    pub(crate) ca_trusted: bool,
    pub(crate) ca_installed_untrusted: bool,
    pub(crate) ca_optional_web: bool,
    pub(crate) active_external_ca: Option<String>,
    pub(crate) detected_external_ca: Option<String>,
    pub(crate) traffic: OnboardingTraffic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChecklistStep {
    pub(crate) id: ChecklistStepId,
    pub(crate) status: StepStatus,
    pub(crate) title: String,
    pub(crate) hint: String,
}

/// Pure computation of the 4-step onboarding checklist state and bilingual hints.
pub(crate) fn compute_onboarding_checklist(
    input: &ChecklistInput,
    lang: Lang,
) -> [ChecklistStep; 4] {
    [
        step_proxy_listening(input, lang),
        step_root_ca_trusted(input, lang),
        step_first_http(input, lang),
        step_first_https(input, lang),
    ]
}

/// Counts verifiable steps that are completed (`ProxyListening`, `FirstHttp`, `FirstHttps`).
///
/// `RootCaTrusted` is excluded because desktop cannot verify whether mobile/remote clients
/// have trusted the CA until real HTTPS traffic arrives.
pub(crate) fn completed_checklist_count(steps: &[ChecklistStep; 4]) -> usize {
    steps
        .iter()
        .filter(|s| s.id != ChecklistStepId::RootCaTrusted && s.status == StepStatus::Done)
        .count()
}

fn make_step(
    id: ChecklistStepId,
    status: StepStatus,
    title: &str,
    hint: impl Into<String>,
) -> ChecklistStep {
    ChecklistStep {
        id,
        status,
        title: title.to_string(),
        hint: hint.into(),
    }
}

fn step_proxy_listening(input: &ChecklistInput, lang: Lang) -> ChecklistStep {
    let (status, hint) = if !input.running {
        (
            StepStatus::ActionRequired,
            t(
                lang,
                "代理未启动，点击右侧「开始」监听本地端口",
                "Proxy stopped — click Start to begin listening",
            )
            .to_string(),
        )
    } else if input.listen_addr.is_empty() {
        (
            StepStatus::Done,
            t(lang, "代理监听已启动", "Proxy is listening").to_string(),
        )
    } else {
        (
            StepStatus::Done,
            match lang {
                Lang::Zh => format!("正在监听 {}", input.listen_addr),
                Lang::En => format!("Listening on {}", input.listen_addr),
            },
        )
    };
    let title = if input.running {
        t(lang, "代理已监听", "Proxy listening")
    } else {
        t(lang, "启动代理监听", "Start proxy listener")
    };
    make_step(ChecklistStepId::ProxyListening, status, title, hint)
}

fn step_root_ca_trusted(input: &ChecklistInput, lang: Lang) -> ChecklistStep {
    let (status, hint) = if input.ca_optional_web {
        (
            StepStatus::Info,
            t(
                lang,
                "服务端模式 · 请在客户端设备信任服务端 CA，是否生效将在收到首条 HTTPS 时验证",
                "Server mode · Trust the server CA on client devices; verified on the first HTTPS flow",
            )
            .to_string(),
        )
    } else if input.ca_trusted {
        let hint = match (input.active_external_ca.as_deref(), lang) {
            (Some(tool), Lang::Zh) => format!(
                "本机已复用 {tool} 证书 · 手机等远程设备需扫码或访问 /zniff，无法由本机检测是否已信任"
            ),
            (Some(tool), Lang::En) => format!(
                "Host reusing {tool} CA · Mobile/remote clients need /zniff and cannot be detected from host"
            ),
            (None, _) => t(
                lang,
                "本机系统库已信任 · 手机等远程设备需扫码或访问 /zniff，无法由本机检测是否已信任",
                "Host store trusted · Mobile/remote clients need /zniff and cannot be detected from host",
            )
            .to_string(),
        };
        (StepStatus::Info, hint)
    } else if input.ca_installed_untrusted {
        (
            StepStatus::ActionRequired,
            t(
                lang,
                "本机证书已安装但尚未信任；点击信任，或改用隔离浏览器 / 手机扫码（远程设备状态无法提前检测）",
                "Host CA installed but untrusted; trust it, or use Isolated Browser / Mobile QR (remote trust cannot be pre-checked)",
            )
            .to_string(),
        )
    } else {
        let hint = match (input.detected_external_ca.as_deref(), lang) {
            (Some(tool), Lang::Zh) => format!(
                "本机未安装（可复用 {tool} 证书）· 手机抓包请扫码访问 /zniff；客户端信任状态将在首条 HTTPS 时验证"
            ),
            (Some(tool), Lang::En) => format!(
                "Host CA not installed ({tool} CA detected) · Mobile: scan QR /zniff; client trust is verified on first HTTPS"
            ),
            (None, _) => t(
                lang,
                "本机未安装（仅系统代理需要）· 手机抓包请扫码访问 /zniff；客户端信任状态将在首条 HTTPS 时验证",
                "Host CA not installed (host proxy only) · Mobile: scan QR /zniff; client trust is verified on first HTTPS",
            )
            .to_string(),
        };
        (StepStatus::Info, hint)
    };
    make_step(
        ChecklistStepId::RootCaTrusted,
        status,
        t(
            lang,
            "证书准备（本机 / 移动端）",
            "Certificate Setup (Host / Mobile)",
        ),
        hint,
    )
}

fn step_first_http(input: &ChecklistInput, lang: Lang) -> ChecklistStep {
    let (status, hint) = if input.traffic.total_flows > 0 {
        let n = input.traffic.total_flows;
        (
            StepStatus::Done,
            match lang {
                Lang::Zh => format!("已捕获 {n} 条流量"),
                Lang::En => format!("Captured {n} flow(s)"),
            },
        )
    } else if !input.running {
        (
            StepStatus::Waiting,
            t(
                lang,
                "请先完成第 1 步启动代理监听",
                "Start the proxy in step 1 first",
            )
            .to_string(),
        )
    } else if input.ca_optional_web {
        (
            StepStatus::Waiting,
            t(
                lang,
                "等待流量：复制下方代理地址或扫手机二维码，并将客户端 HTTP 代理指向它",
                "Waiting for traffic: copy the proxy address below (or scan QR) and point a client HTTP proxy here",
            )
            .to_string(),
        )
    } else {
        (
            StepStatus::Waiting,
            t(
                lang,
                "等待流量：打开下方隔离浏览器 / 代理终端，或将客户端代理指向监听地址",
                "Waiting for traffic: open Isolated Browser / Proxied Terminal, or point a client here",
            )
            .to_string(),
        )
    };
    make_step(
        ChecklistStepId::FirstHttp,
        status,
        t(lang, "收到第一条 HTTP", "First HTTP received"),
        hint,
    )
}

fn step_first_https(input: &ChecklistInput, lang: Lang) -> ChecklistStep {
    let (status, hint) = if input.traffic.has_decrypted_https {
        (
            StepStatus::Done,
            t(lang, "HTTPS 流量已成功解密", "HTTPS traffic decrypted"),
        )
    } else if input.traffic.has_tls_error {
        (
            StepStatus::ActionRequired,
            t(
                lang,
                "检测到 TLS 握手失败：请检查证书信任，或该应用启用了证书钉扎（可加入直通）",
                "TLS handshake error: verify CA trust, or bypass TLS if the app uses pinning",
            ),
        )
    } else if input.traffic.total_flows > 0 {
        (
            StepStatus::Waiting,
            t(
                lang,
                "仅收到明文 HTTP；访问任意 HTTPS 地址验证解密（失败请检查 CA 或证书钉扎）",
                "Only plain HTTP arrived; visit an HTTPS URL to verify (check CA/pinning if it fails)",
            ),
        )
    } else if !input.ca_optional_web && !input.ca_trusted {
        (
            StepStatus::Waiting,
            t(
                lang,
                "信任根证书或使用隔离浏览器访问任意 HTTPS 站点即可完成",
                "Trust the CA or open Isolated Browser and visit any HTTPS site",
            ),
        )
    } else {
        (
            StepStatus::Waiting,
            t(
                lang,
                "访问任意 HTTPS 站点即可验证解密",
                "Visit any HTTPS site to verify decryption",
            ),
        )
    };
    make_step(
        ChecklistStepId::FirstHttps,
        status,
        t(lang, "收到第一条解密的 HTTPS", "First decrypted HTTPS"),
        hint,
    )
}

pub(crate) fn current_checklist_input(props: &OnboardingProps) -> ChecklistInput {
    #[cfg(target_arch = "wasm32")]
    let (ca_trusted, ca_installed_untrusted, ca_optional_web, active_ext, detected_ext) =
        (false, false, true, None, None);

    #[cfg(not(target_arch = "wasm32"))]
    let (ca_trusted, ca_installed_untrusted, ca_optional_web, active_ext, detected_ext) = {
        let status = props.ca_ui.status.get();
        let active = props
            .ca_ui
            .active_external
            .with(|ext| ext.as_ref().map(|item| item.tool_name.clone()));
        let detected = props
            .ca_ui
            .detected_external
            .with(|items| items.first().map(|item| item.tool_name.clone()));
        (
            status == ca::CaStatus::Trusted,
            status == ca::CaStatus::InstalledUntrusted,
            false,
            active,
            detected,
        )
    };

    ChecklistInput {
        running: props.running.get(),
        listen_addr: props.listen.get(),
        ca_trusted,
        ca_installed_untrusted,
        ca_optional_web,
        active_external_ca: active_ext,
        detected_external_ca: detected_ext,
        traffic: props.onboarding_traffic.get(),
    }
}

/// Reactive 4-step setup checklist card rendered at the top of the onboarding view.
pub(crate) fn onboarding_checklist(props: &OnboardingProps) -> impl IntoElement {
    let props_memo = props.clone();
    let langs = ui_langs();
    let steps = computed(move || {
        compute_onboarding_checklist(&current_checklist_input(&props_memo), ui_lang(langs))
    });

    let header = ui_row_between()
        .child(section_title(tr("准备清单", "Setup Checklist")))
        .child(
            ui_mono_xs(move || -> SharedString {
                let done = steps.with(completed_checklist_count);
                match ui_lang(langs) {
                    Lang::Zh => format!("{done}/{VERIFIABLE_CHECKLIST_TOTAL} 已完成").into(),
                    Lang::En => format!("{done}/{VERIFIABLE_CHECKLIST_TOTAL} ready").into(),
                }
            })
            .tabular_nums()
            .font_weight(UI_WEIGHT_MEDIUM)
            .text_color(fg_muted()),
        );

    let step_ids = [
        ChecklistStepId::ProxyListening,
        ChecklistStepId::RootCaTrusted,
        ChecklistStepId::FirstHttp,
        ChecklistStepId::FirstHttps,
    ];
    let mut card = ui_card().gap_2().px_3p5().border_color(border_strong());
    for (index, step_id) in step_ids.into_iter().enumerate() {
        if index > 0 {
            card = card.child(ui_divider().bg(border_subtle()));
        }
        card = card.child(checklist_step_row(props, steps, index, step_id));
    }

    ui_col().w_full().gap_2().child(header).child(card)
}

fn checklist_step_row(
    props: &OnboardingProps,
    steps: Memo<[ChecklistStep; 4]>,
    index: usize,
    step_id: ChecklistStepId,
) -> impl IntoElement {
    let content = ui_col()
        .flex_1()
        .min_w(px(0.0))
        .gap_0p5()
        .child(
            text(move || -> SharedString { steps.with(|s| s[index].title.clone().into()) })
                .text_size(px(TEXT_MD))
                .font_weight(UI_WEIGHT_MEDIUM)
                .text_color(fg_primary()),
        )
        .child(
            ui_xs(move || -> SharedString { steps.with(|s| s[index].hint.clone().into()) })
                .text_color(move || {
                    let action_req = step_id == ChecklistStepId::FirstHttps
                        && steps.with(|s| s[index].status) == StepStatus::ActionRequired;
                    ui_pick(action_req, status_warn_fg(), fg_muted())
                }),
        );

    let content = match step_id {
        ChecklistStepId::ProxyListening => content.child(step_proxy_actions(props)),
        ChecklistStepId::RootCaTrusted => content.child(step_ca_actions(props)),
        ChecklistStepId::FirstHttp | ChecklistStepId::FirstHttps => content,
    };

    view()
        .w_full()
        .flex_row()
        .items_start()
        .gap_2p5()
        .child(checklist_step_badge(steps, index, step_id))
        .child(content)
}

fn step_badge_visual(status: StepStatus) -> (AdaptiveColor, Option<(Glyph, AdaptiveColor)>) {
    match status {
        StepStatus::Done => (status_ok_bg(), Some((Glyph::Check, status_ok_fg()))),
        StepStatus::Info => (accent_blue_soft(), Some((Glyph::Info, accent_blue_text()))),
        StepStatus::ActionRequired => (status_warn_bg(), Some((Glyph::Alert, status_warn_fg()))),
        StepStatus::Waiting => (bg_control(), None),
    }
}

fn checklist_step_badge(
    steps: Memo<[ChecklistStep; 4]>,
    index: usize,
    step_id: ChecklistStepId,
) -> impl IntoElement {
    let num_label = match step_id {
        ChecklistStepId::ProxyListening => "1",
        ChecklistStepId::RootCaTrusted => "",
        ChecklistStepId::FirstHttp => "2",
        ChecklistStepId::FirstHttps => "3",
    };

    let badge = view()
        .w(px(18.0))
        .h(px(18.0))
        .mt(px(1.0))
        .rounded_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(move || step_badge_visual(steps.with(|s| s[index].status)).0)
        .child(dynamic(move || {
            match step_badge_visual(steps.with(|s| s[index].status)).1 {
                Some((glyph, fg)) => {
                    glyph_px(11.0, move || glyph, move || color(fg)).into_element()
                }
                None => ui_mono_xs(num_label)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg_muted())
                    .into_element(),
            }
        }));

    if step_id == ChecklistStepId::RootCaTrusted {
        badge.tooltip(label_tip(
            "为何不打勾：本机无法读取手机或远程设备的证书信任状态，实际是否就绪会在收到第一条解密的 HTTPS 流量时自动确认",
            "Why no checkmark: desktop cannot inspect mobile or remote trust stores; readiness is confirmed automatically once the first decrypted HTTPS flow arrives",
        ))
    } else {
        badge
    }
}

fn step_proxy_actions(props: &OnboardingProps) -> impl IntoElement {
    let (running, controls) = (props.running, props.controls.clone());
    when(
        move || !running.get(),
        move || {
            let c = controls.clone();
            view()
                .w_full()
                .pt_1()
                .flex_row()
                .child(checklist_action_chip(
                    tr("开始", "Start"),
                    true,
                    move || toggle_capture(c.clone()),
                ))
        },
    )
}

fn mobile_qr_chip(props: &OnboardingProps) -> impl IntoElement {
    let (ctrl, running, pending_qr, qr_open) = (
        props.controls.clone(),
        props.running,
        props.pending_qr,
        props.qr_open,
    );
    checklist_action_chip(tr("手机扫码", "Mobile QR"), false, move || {
        trigger_mobile_qr(&ctrl, running, pending_qr, qr_open);
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn step_ca_actions(props: &OnboardingProps) -> impl IntoElement {
    let (ca_ui, controls, install_ca) = (
        props.ca_ui,
        props.controls.clone(),
        props.install_ca.clone(),
    );
    let langs = ui_langs();
    let untrusted = move || ca_ui.status.get() != ca::CaStatus::Trusted;

    ui_row()
        .w_full()
        .pt_1()
        .flex_wrap()
        .gap_1p5()
        .child(when(
            move || untrusted() && ca_ui.detected_external.with(|items| !items.is_empty()),
            move || {
                let c = controls.clone();
                checklist_action_chip(
                    move || -> SharedString {
                        let tool = ca_ui
                            .detected_external
                            .with(|items| items.first().map(|i| i.tool_name.clone()))
                            .unwrap_or_default();
                        match ui_lang(langs) {
                            Lang::Zh => format!("复用 {tool}").into(),
                            Lang::En => format!("Reuse {tool}").into(),
                        }
                    },
                    true,
                    move || {
                        if let Some(first) =
                            ca_ui.detected_external.with(|items| items.first().cloned())
                        {
                            use_external_ca(c.clone(), first.id);
                        }
                    },
                )
            },
        ))
        .child(when(untrusted, move || {
            let install_cb = install_ca.clone();
            checklist_action_chip(
                move || -> SharedString {
                    let lang = ui_lang(langs);
                    match ca_ui.status.get() {
                        ca::CaStatus::InstalledUntrusted => {
                            t(lang, "信任本机证书", "Trust Host CA").into()
                        }
                        ca::CaStatus::NotInstalled | ca::CaStatus::Trusted => {
                            t(lang, "安装本机证书", "Install Host CA").into()
                        }
                    }
                },
                false,
                move || install_cb.as_ref()(),
            )
        }))
        .child(mobile_qr_chip(props))
}

#[cfg(target_arch = "wasm32")]
fn step_ca_actions(props: &OnboardingProps) -> impl IntoElement {
    ui_row()
        .w_full()
        .pt_1()
        .flex_wrap()
        .gap_1p5()
        .child(mobile_qr_chip(props))
}

pub(crate) fn checklist_action_chip(
    label: impl IntoReactive<SharedString>,
    accent: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    ui_chip_button(ControlSize::Xs, move || accent, label, on_press)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{FlowDraft, Protocol, Session};

    fn base_input() -> ChecklistInput {
        ChecklistInput {
            running: false,
            listen_addr: String::new(),
            ca_trusted: false,
            ca_installed_untrusted: false,
            ca_optional_web: false,
            active_external_ca: None,
            detected_external_ca: None,
            traffic: OnboardingTraffic::default(),
        }
    }

    #[test]
    fn checklist_initial_stopped_and_untrusted() {
        let steps_zh = compute_onboarding_checklist(&base_input(), Lang::Zh);
        assert_eq!(steps_zh[0].status, StepStatus::ActionRequired);
        assert_eq!(steps_zh[0].title, "启动代理监听");

        let steps = compute_onboarding_checklist(&base_input(), Lang::En);
        assert_eq!(steps[0].status, StepStatus::ActionRequired);
        assert_eq!(steps[0].title, "Start proxy listener");
        assert_eq!(steps[1].status, StepStatus::Info);
        assert_eq!(steps[2].status, StepStatus::Waiting);
        assert_eq!(steps[3].status, StepStatus::Waiting);
        assert_eq!(completed_checklist_count(&steps), 0);
        assert!(steps[0].hint.contains("Start"));
        assert!(steps[1].title.contains("Host / Mobile"));
        assert!(steps[1].hint.contains("/zniff"));
        assert!(steps[1].hint.contains("verified on first HTTPS"));
    }

    #[test]
    fn checklist_proxy_listening_and_ca_trusted_transitions() {
        let mut input = base_input();
        input.running = true;
        input.listen_addr = "127.0.0.1:8877".into();
        let steps = compute_onboarding_checklist(&input, Lang::Zh);
        assert_eq!(steps[0].status, StepStatus::Done);
        assert_eq!(steps[0].title, "代理已监听");
        assert!(steps[0].hint.contains("127.0.0.1:8877"));
        assert_eq!(steps[1].status, StepStatus::Info);
        assert_eq!(completed_checklist_count(&steps), 1);
        assert!(steps[1].hint.contains("/zniff"));

        // Even when host CA is trusted, Step 2 stays Info and does not count as Done.
        input.ca_trusted = true;
        let steps = compute_onboarding_checklist(&input, Lang::En);
        assert_eq!(steps[0].title, "Proxy listening");
        assert_eq!(steps[1].status, StepStatus::Info);
        assert_eq!(completed_checklist_count(&steps), 1);
        assert!(steps[1].hint.contains("/zniff"));
        assert!(steps[1].hint.contains("cannot be detected from host"));

        input.active_external_ca = Some("Charles".into());
        let steps = compute_onboarding_checklist(&input, Lang::Zh);
        assert_eq!(steps[1].status, StepStatus::Info);
        assert!(steps[1].hint.contains("Charles"));
        assert!(steps[1].hint.contains("/zniff"));
        assert!(steps[1].hint.contains("无法由本机检测"));
    }

    #[test]
    fn checklist_ca_installed_untrusted_and_detected_external() {
        let mut input = base_input();
        input.ca_installed_untrusted = true;
        let steps = compute_onboarding_checklist(&input, Lang::En);
        assert_eq!(steps[1].status, StepStatus::ActionRequired);
        assert!(steps[1].hint.contains("untrusted"));
        assert!(steps[1].hint.contains("cannot be pre-checked"));

        input.ca_installed_untrusted = false;
        input.detected_external_ca = Some("Whistle".into());
        let steps = compute_onboarding_checklist(&input, Lang::Zh);
        assert_eq!(steps[1].status, StepStatus::Info);
        assert!(steps[1].hint.contains("Whistle"));
        assert!(steps[1].hint.contains("/zniff"));
    }

    #[test]
    fn checklist_wasm_marks_ca_info() {
        let mut input = base_input();
        input.running = true;
        input.ca_optional_web = true;
        let steps = compute_onboarding_checklist(&input, Lang::En);
        assert_eq!(steps[1].status, StepStatus::Info);
        assert_eq!(completed_checklist_count(&steps), 1);
    }

    #[test]
    fn checklist_http_only_and_tls_error_and_https_success() {
        let mut input = base_input();
        input.running = true;
        input.ca_trusted = true;

        // Plain HTTP only -> 2/3 verifiable steps ready
        input.traffic = OnboardingTraffic {
            total_flows: 2,
            has_decrypted_https: false,
            has_tls_error: false,
        };
        let steps = compute_onboarding_checklist(&input, Lang::En);
        assert_eq!(steps[2].status, StepStatus::Done);
        assert_eq!(steps[3].status, StepStatus::Waiting);
        assert!(steps[3].hint.contains("plain HTTP"));
        assert_eq!(completed_checklist_count(&steps), 2);

        // TLS error without decrypted HTTPS
        input.traffic.has_tls_error = true;
        let steps = compute_onboarding_checklist(&input, Lang::Zh);
        assert_eq!(steps[2].status, StepStatus::Done);
        assert_eq!(steps[3].status, StepStatus::ActionRequired);
        assert!(steps[3].hint.contains("TLS"));

        // Decrypted HTTPS succeeds -> all 3 verifiable steps done
        input.traffic.has_decrypted_https = true;
        let steps = compute_onboarding_checklist(&input, Lang::En);
        assert_eq!(steps[3].status, StepStatus::Done);
        assert_eq!(
            completed_checklist_count(&steps),
            VERIFIABLE_CHECKLIST_TOTAL
        );
    }

    #[test]
    fn onboarding_traffic_classifies_session_flows() {
        let mut session = Session::default();
        // Plain HTTP flow
        session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "example.com".into(),
            path: "/".into(),
            url: "http://example.com/".into(),
            request_headers: vec![],
        });
        let t1 = OnboardingTraffic::from_flows(session.iter());
        assert_eq!(t1.total_flows, 1);
        assert!(!t1.has_decrypted_https);
        assert!(!t1.has_tls_error);

        // Failed TLS tunnel
        let err_id = session.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: "CONNECT".into(),
            host: "pinned.example.com".into(),
            path: String::new(),
            url: "https://pinned.example.com:443".into(),
            request_headers: vec![],
        });
        session.set_error(err_id, "client TLS handshake failed: unknown ca");
        let t2 = OnboardingTraffic::from_flows(session.iter());
        assert_eq!(t2.total_flows, 2);
        assert!(!t2.has_decrypted_https);
        assert!(t2.has_tls_error);

        // Decrypted HTTPS/HTTP2 flow
        session.open(FlowDraft {
            protocol: Protocol::Http2,
            method: "GET".into(),
            host: "api.example.com".into(),
            path: "/v1".into(),
            url: "https://api.example.com/v1".into(),
            request_headers: vec![],
        });
        let t3 = OnboardingTraffic::from_flows(session.iter());
        assert_eq!(t3.total_flows, 3);
        assert!(t3.has_decrypted_https);
        assert!(t3.has_tls_error);
    }

    fn add_tunnel_flow(
        session: &mut Session,
        method: &str,
        host: &str,
        port: u16,
        notice: Option<&str>,
        error: Option<&str>,
    ) -> u64 {
        let id = session.open(FlowDraft {
            protocol: Protocol::Tunnel,
            method: method.into(),
            host: host.into(),
            path: format!(":{port}"),
            url: format!("{host}:{port}"),
            request_headers: vec![],
        });
        if let Some(n) = notice {
            session.set_tunnel_notice(id, n);
        }
        if let Some(e) = error {
            session.set_error(id, e);
        }
        id
    }

    #[test]
    fn onboarding_traffic_excludes_non_http_and_bypass_passthrough_tunnels() {
        let mut session = Session::default();
        session.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "GET".into(),
            host: "api.vicanso.dev".into(),
            path: "/health".into(),
            url: "http://api.vicanso.dev/health".into(),
            request_headers: vec![],
        });
        add_tunnel_flow(
            &mut session,
            "TCP",
            "tcp.vicanso.dev",
            9000,
            Some(session::TUNNEL_NOTICE_NOT_TLS),
            None,
        );
        add_tunnel_flow(
            &mut session,
            "TCP",
            "smtp.vicanso.dev",
            2525,
            Some(session::TUNNEL_NOTICE_SERVER_FIRST),
            None,
        );
        add_tunnel_flow(
            &mut session,
            "TLS",
            "tls.vicanso.dev",
            8443,
            Some(session::TUNNEL_NOTICE_NON_HTTP_TLS),
            None,
        );
        add_tunnel_flow(
            &mut session,
            "CONNECT",
            "bypass.vicanso.dev",
            443,
            Some(session::TUNNEL_NOTICE_BYPASS),
            None,
        );
        add_tunnel_flow(
            &mut session,
            "TCP",
            "down.vicanso.dev",
            9001,
            None,
            Some("隧道连接源站失败: connection refused"),
        );

        let traffic = OnboardingTraffic::from_flows(session.iter());
        assert_eq!(traffic.total_flows, 6);
        assert!(!traffic.has_decrypted_https);
        assert!(!traffic.has_tls_error);

        let mut input = base_input();
        input.running = true;
        input.traffic = traffic;
        for lang in [Lang::Zh, Lang::En] {
            let steps = compute_onboarding_checklist(&input, lang);
            assert_eq!(steps[3].status, StepStatus::Waiting);
            assert!(!steps[3].hint.contains("TLS 握手失败"));
            assert!(!steps[3].hint.contains("TLS handshake error"));
        }

        // Genuine CONNECT TLS handshake failure still triggers has_tls_error.
        add_tunnel_flow(
            &mut session,
            "CONNECT",
            "pinned.vicanso.dev",
            443,
            None,
            Some("client TLS handshake failed: unknown ca"),
        );
        let after_real_fail = OnboardingTraffic::from_flows(session.iter());
        assert!(after_real_fail.has_tls_error);
        input.traffic = after_real_fail;
        assert_eq!(
            compute_onboarding_checklist(&input, Lang::Zh)[3].status,
            StepStatus::ActionRequired
        );

        // Genuine client TLS error on Http11 note also triggers has_tls_error.
        let mut s2 = Session::default();
        let h1_tls_err = s2.open(FlowDraft {
            protocol: Protocol::Http11,
            method: "CONNECT".into(),
            host: "mtls.vicanso.dev".into(),
            path: "/".into(),
            url: "https://mtls.vicanso.dev:443".into(),
            request_headers: vec![],
        });
        s2.set_error(h1_tls_err, "客户端 TLS 超时");
        assert!(OnboardingTraffic::from_flows(s2.iter()).has_tls_error);
    }
}
